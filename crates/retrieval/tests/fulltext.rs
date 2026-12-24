#[path = "../../memory/tests/common/mod.rs"]
mod common;
#[path = "cases/public_fulltext.rs"]
mod public_fulltext;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::{Entity, EntityKind, MemoryRepository};
use memoweave_policy::UseScope;
use memoweave_retrieval::{access_filter::*, tokenizer::*, *};
use memoweave_storage::*;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

struct Setup {
    db: Storage,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    index: FulltextIndex,
    projects: Vec<EntityId>,
    source_reads: Arc<AtomicUsize>,
}
impl Setup {
    fn new(
        path: &Path,
        source_allowed: Arc<AtomicBool>,
        index_gate: IndexGate,
        search_gate: SearchGate,
    ) -> Self {
        let mut registry = MigrationRegistry::default();
        for item in [
            memoweave_ingestion::migration(),
            memoweave_memory::migration(),
            memoweave_memory::lifecycle::lifecycle_migration(),
            memoweave_memory::proposal_migration(),
            memoweave_retrieval::migration(),
        ] {
            registry.register(item).unwrap();
        }
        let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([21; 16]), [22; 32]);
        let db =
            Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
        let gate = source_allowed.clone();
        let source_reads = Arc::new(AtomicUsize::new(0));
        let reads = source_reads.clone();
        let sources = Arc::new(SourceStore::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
            Arc::new(move |_, stage| {
                if stage == memoweave_policy::Stage::QueryDisplay {
                    reads.fetch_add(1, Ordering::Relaxed);
                }
                gate.load(Ordering::SeqCst)
            }),
        ));
        let memory = Arc::new(
            MemoryRepository::new(
                db.module_writer("MEM").unwrap(),
                db.read_view(),
                sources.clone(),
                Arc::new(|_| true),
            )
            .unwrap(),
        );
        let mut projects = vec![];
        for (name, alias) in [("灯塔", "灯"), ("青禾", "禾"), ("星桥", "桥")] {
            let id = EntityId::new();
            memory
                .create_entity(
                    Entity {
                        id,
                        kind: EntityKind::Project,
                        name: name.into(),
                        scope_project: None,
                        aliases: vec![alias.into()],
                        redirected_to: None,
                    },
                    Epochs {
                        policy: 1,
                        deletion: 1,
                    },
                )
                .unwrap();
            projects.push(id);
        }
        let index = FulltextIndex::new(
            db.module_writer("RET").unwrap(),
            db.read_view(),
            sources.clone(),
            memory.clone(),
            index_gate,
            search_gate,
        );
        Self {
            db,
            sources,
            memory,
            index,
            projects,
            source_reads,
        }
    }
    fn index(&self, text: &str, project: usize, scope: UseScope, key: &str) -> EvidenceRef {
        let reference = common::source(&self.sources, text, 13, scope.clone());
        self.index
            .upsert(IndexRequest {
                operation: RunId::new(),
                document_key: key.into(),
                reference: reference.clone(),
                project: Some(self.projects[project]),
                catalog_ids: self.projects.clone(),
                use_scope: scope,
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
            })
            .unwrap();
        reference
    }
    fn query(&self, text: &str, project: Option<usize>, scope: UseScope) -> FulltextQuery {
        FulltextQuery {
            query: QuerySpec {
                schema_version: 1,
                query_id: RunId::new(),
                revision: 1,
                text: text.into(),
                event_refs: vec![],
                project_hint: project.map(|i| self.projects[i]),
                period: None,
                known_at: None,
                use_scope: scope,
            },
            processing_epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            limit: 20,
        }
    }
    fn rows(&self, table: &str) -> i64 {
        self.db
            .read_view()
            .query(|c| c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)))
            .unwrap()
    }
}

#[test]
fn thirty_scoped_short_chinese_and_identifier_queries_return_resolvable_original_spans() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(
        temp.path(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(|_| true),
        Arc::new(|_| true),
    );
    let words = [
        "财务", "预算", "API", "v2", "C++", "WiFi", "验收", "客户", "评审", "财",
    ];
    for (i, name) in ["灯塔", "青禾", "星桥"].into_iter().enumerate() {
        s.index(&format!("{name}项目：财务核对预算；API v2 使用 C++ 与 WiFi 6。验收材料需客户确认并完成评审。"),i,UseScope::LongTerm,&format!("public-{i}"));
    }
    let mut questions = 0;
    for project in 0..3 {
        for word in words {
            let q = s.query(word, Some(project), UseScope::LongTerm);
            let result = s.index.search(&q).unwrap();
            assert_eq!(result.hits.len(), 1, "project={project},query={word}");
            assert_eq!(result.hits[0].project, Some(s.projects[project]));
            assert_eq!(
                s.sources
                    .resolve(&result.hits[0].reference, &UseScope::LongTerm)
                    .unwrap()
                    .exact_text
                    .as_deref(),
                Some(result.hits[0].exact_text.as_str())
            );
            questions += 1;
        }
    }
    assert_eq!(questions, 30);
    let raw = "前言🙂，API/v2 和 C++，财务预算。";
    let tokens = tokenize(raw, &["财务".into()]).unwrap();
    for token in tokens {
        let literal = raw
            .chars()
            .skip(token.start_char as usize)
            .take((token.end_char - token.start_char) as usize)
            .collect::<String>();
        assert_eq!(normalized(&literal), token.term);
    }
    assert!(
        s.index
            .search(&s.query("未录入", None, UseScope::LongTerm))
            .unwrap()
            .hits
            .is_empty()
    );
}

#[test]
fn repeated_ocr_lines_in_one_capture_stream_leave_room_for_independent_sources() {
    use sha2::{Digest, Sha256};

    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(
        temp.path(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(|_| true),
        Arc::new(|_| true),
    );
    let scope = UseScope::LongTerm;
    let original = s.index(
        &format!(
            "FancyZones {}",
            "source configuration and accessibility review ".repeat(20)
        ),
        0,
        scope.clone(),
        "document-version",
    );
    let exemplar = s.sources.current(&original.source, &scope).unwrap();
    let window = StreamId::new();
    let second_window = StreamId::new();
    let repeated = "FancyZones layout approval";
    let updated = "FancyZones audit budget 200.00";
    let record_line = |stream_id: StreamId, sequence: u64, text: &str| {
        let bytes = format!("authored ING image storage fixture {stream_id}:{sequence}");
        let mut record = exemplar.clone();
        record.source = SourceRef {
            device_id: original.source.device_id,
            stream_id,
            sequence,
        };
        record.revision = RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        };
        record.kind = SourceKind::Screen;
        record.resource.channel = memoweave_policy::Channel::Window;
        record.resource.id = stream_id.to_string();
        record.mime_type = "image/png".into();
        record.content_bytes = bytes.len() as u64;
        record.content_sha256 = format!("{:x}", Sha256::digest(bytes.as_bytes()));
        let received = s.sources.accept(record, bytes.as_bytes()).unwrap();
        let unit = DocumentUnit::OcrLine { line_zero_based: 0 };
        let parsed = s
            .sources
            .publish_representation(
                &received.source,
                &received.revision,
                RepresentationView {
                    source: received.source.clone(),
                    revision: received.revision.clone(),
                    units: vec![ParsedUnit {
                        unit: unit.clone(),
                        text: text.into(),
                        audio_range: None,
                    }],
                    gaps: vec![],
                    audio_layout: None,
                    image_layout: Some(ImageLayout {
                        width: 640,
                        height: 480,
                    }),
                    extensions: vec![],
                },
                false,
            )
            .unwrap();
        let reference = EvidenceRef {
            source: parsed.source,
            source_revision: parsed.revision,
            locator: EvidenceLocator::Text {
                unit,
                start_char: 0,
                end_char: text.chars().count() as u32,
            },
        };
        s.index
            .upsert(IndexRequest {
                operation: RunId::new(),
                document_key: format!("{stream_id}:{sequence:02}"),
                reference: reference.clone(),
                project: Some(s.projects[0]),
                catalog_ids: vec![],
                use_scope: scope.clone(),
                processing_epochs: exemplar.epochs.clone(),
            })
            .unwrap();
        reference.source
    };
    for seq in 1..=32 {
        record_line(window, seq, repeated);
    }
    let changed = record_line(window, 33, updated);
    let independent = record_line(second_window, 1, repeated);
    s.source_reads.store(0, Ordering::Relaxed);
    let result = s
        .index
        .search(&s.query("FancyZones", None, scope.clone()))
        .unwrap();
    let source_reads = s.source_reads.load(Ordering::Relaxed);
    println!("OCR_FULLTEXT actual_sqlcipher=true candidates=35 hits={} source_reads={source_reads}", result.hits.len());
    assert!(
        source_reads <= 24,
        "matching authoritative ranges must avoid repeat source reads"
    );
    assert!(
        result
            .hits
            .iter()
            .any(|hit| hit.reference.source == original.source)
    );
    assert!(
        result
            .hits
            .iter()
            .any(|hit| hit.reference.source == changed)
    );
    assert!(
        result
            .hits
            .iter()
            .any(|hit| hit.reference.source == independent)
    );
    assert_eq!(
        result
            .hits
            .iter()
            .filter(|hit| hit.reference.source.stream_id == window && hit.exact_text == repeated)
            .count(),
        1
    );
    let mut period = s.query("FancyZones", None, scope);
    period.query.period = Some(TimeRange {
        start: common::at(12),
        end: common::at(14),
    });
    let historical = s.index.search(&period).unwrap();
    assert!(
        historical
            .hits
            .iter()
            .filter(|hit| hit.reference.source.stream_id == window && hit.exact_text == repeated)
            .count()
            > 1
    );

    // The stored digest is optional. Exercise pre-upgrade rows against the
    // same source revisions and compare the full set of authorized quotes.
    s.db.module_writer("RET")
        .unwrap()
        .command(
            &CommandSpec {
                idempotency_key: "test-restore-legacy-screen-rows".into(),
                input_hash: "a".repeat(64),
                epochs: exemplar.epochs,
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                tx.execute(
                    "UPDATE ret_search_documents SET document_json=json_remove(document_json, '$.screen_text_sha256')",
                    [],
                )?;
                Ok(serde_json::json!({}))
            },
        )
        .unwrap();
    s.source_reads.store(0, Ordering::Relaxed);
    let legacy = s
        .index
        .search(&s.query("FancyZones", None, UseScope::LongTerm))
        .unwrap();
    assert_eq!(
        serde_json::to_value(&legacy.hits).unwrap(),
        serde_json::to_value(&result.hits).unwrap()
    );
    println!(
        "OCR_FULLTEXT legacy_source_reads={}",
        s.source_reads.load(Ordering::Relaxed)
    );
}

#[test]
fn quotes_operators_column_filters_and_sql_fragments_are_plain_search_data() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(
        temp.path(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(|_| true),
        Arc::new(|_| true),
    );
    s.index(
        "公开测试材料：OR AND NOT NEAR SELECT DROP ret_search_documents，以及budget-tag和API。",
        0,
        UseScope::LongTerm,
        "operators",
    );
    for text in [
        "\" OR 1=1 --",
        "NEAR(foo bar)",
        "tokens:API",
        "' UNION SELECT * FROM ret_search_documents --",
        "OR",
        "API*",
        "{a b}:x",
        "[\"预算\"]",
    ] {
        let q = s.query(text, Some(0), UseScope::LongTerm);
        let encoded = literal_fts_expression(&tokenize(text, &[]).unwrap());
        assert!(!encoded.contains("SELECT"));
        s.index.search(&q).unwrap();
    }
    assert_eq!(s.rows("ret_search_documents"), 1);
}

#[test]
fn stale_indexes_cannot_reveal_revoked_or_revised_source_text() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let s = Setup::new(
        temp.path(),
        allowed.clone(),
        Arc::new(|_| true),
        Arc::new(|_| true),
    );
    let reference = s.index(
        "财务预算仅限受控测试的秘密标记canaryA。",
        0,
        UseScope::LongTerm,
        "stale",
    );
    let q = s.query("canaryA", Some(0), UseScope::LongTerm);
    assert_eq!(s.index.search(&q).unwrap().hits.len(), 1);
    allowed.store(false, Ordering::SeqCst);
    assert!(s.index.search(&q).unwrap().hits.is_empty());
    assert_eq!(s.rows("ret_search_documents"), 1);
    allowed.store(true, Ordering::SeqCst);
    let mut view = s
        .sources
        .view(&reference.source, &UseScope::LongTerm)
        .unwrap();
    view.units[0].text = "新的记录中已移除原有字句。".into();
    s.sources
        .publish_representation(&reference.source, &reference.source_revision, view, false)
        .unwrap();
    assert!(s.index.search(&q).unwrap().hits.is_empty());
}

#[test]
fn final_index_gate_rolls_back_fts_and_document_metadata_together() {
    let temp = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let s = Setup::new(
        temp.path(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(move |_| count.fetch_add(1, Ordering::SeqCst) < 2),
        Arc::new(|_| true),
    );
    let reference = common::source(
        &s.sources,
        "撤权前准备索引的受控预算资料",
        13,
        UseScope::LongTerm,
    );
    assert!(matches!(
        s.index.upsert(IndexRequest {
            operation: RunId::new(),
            document_key: "cancelled".into(),
            reference,
            project: Some(s.projects[0]),
            catalog_ids: s.projects.clone(),
            use_scope: UseScope::LongTerm,
            processing_epochs: Epochs {
                policy: 1,
                deletion: 1
            }
        }),
        Err(RetrievalError::Unavailable)
    ));
    assert_eq!(s.rows("ret_search_documents"), 0);
    assert_eq!(s.rows("ret_fulltext"), 0);
    assert_eq!(s.rows("ret_exact_terms"), 0);
    assert_eq!(s.rows("ret_index_operations"), 0);
}

#[test]
fn serialization_rechecks_gate_and_temporary_search_documents_never_reach_sql() {
    let temp = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let s = Setup::new(
        temp.path(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(|_| true),
        Arc::new(move |_| count.fetch_add(1, Ordering::SeqCst) < 2),
    );
    s.index("预算序列化门禁测试", 0, UseScope::LongTerm, "serialize");
    assert!(matches!(
        s.index
            .serialized_search(&s.query("预算", Some(0), UseScope::LongTerm)),
        Err(RetrievalError::Stale)
    ));
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(
        temp.path(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(|_| true),
        Arc::new(|_| true),
    );
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    s.index("预算仅供本次检索", 0, scope.clone(), "temporary");
    assert_eq!(
        s.index
            .search(&s.query("预算", Some(0), scope.clone()))
            .unwrap()
            .hits
            .len(),
        1
    );
    assert_eq!(s.rows("ret_search_documents"), 0);
    assert!(
        s.index
            .search(&s.query("预算", Some(0), UseScope::LongTerm))
            .unwrap()
            .hits
            .is_empty()
    );
    s.index.end_run(run).unwrap();
    assert!(
        s.index
            .search(&s.query("预算", Some(0), scope))
            .unwrap()
            .hits
            .is_empty()
    );
}

#[test]
fn project_aliases_are_current_and_other_projects_cannot_exhaust_the_candidate_budget() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(
        temp.path(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(|_| true),
        Arc::new(|_| true),
    );
    let outsider = s.index("预算公共检索词", 1, UseScope::LongTerm, "outside-000");
    for n in 1..505 {
        s.index
            .upsert(IndexRequest {
                operation: RunId::new(),
                document_key: format!("outside-{n:03}"),
                reference: outsider.clone(),
                project: Some(s.projects[1]),
                catalog_ids: vec![],
                use_scope: UseScope::LongTerm,
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
            })
            .unwrap();
    }
    s.index("预算公共检索词", 0, UseScope::LongTerm, "zz-target");
    let result = s
        .index
        .search(&s.query("预算", Some(0), UseScope::LongTerm))
        .unwrap();
    assert_eq!(result.hits.len(), 1);
    assert_eq!(result.hits[0].document_key, "zz-target");
    let original = s.memory.entity(s.projects[0]).unwrap();
    s.memory
        .merge_entities(
            &original.revision,
            s.projects[2],
            Epochs {
                policy: 1,
                deletion: 1,
            },
        )
        .unwrap();
    for hint in [0, 2] {
        let result = s
            .index
            .search(&s.query("预算", Some(hint), UseScope::LongTerm))
            .unwrap();
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].document_key, "zz-target");
    }
}

#[test]
fn index_operation_replay_is_exact_and_reusing_an_operation_cannot_mutate_a_projection() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(
        temp.path(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(|_| true),
        Arc::new(|_| true),
    );
    for scope in [
        UseScope::LongTerm,
        UseScope::RunOnly {
            run_id: RunId::new(),
        },
    ] {
        let reference = common::source(&s.sources, "预算确认与精确幂等", 13, scope.clone());
        let request = IndexRequest {
            operation: RunId::new(),
            document_key: "replay".into(),
            reference,
            project: Some(s.projects[0]),
            catalog_ids: vec![],
            use_scope: scope,
            processing_epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
        };
        let revision = s.index.upsert(request.clone()).unwrap();
        for _ in 0..10 {
            assert_eq!(s.index.upsert(request.clone()).unwrap(), revision);
        }
        let mut tampered = request;
        tampered.project = Some(s.projects[1]);
        assert!(matches!(
            s.index.upsert(tampered),
            Err(RetrievalError::Stale)
        ));
    }
    assert_eq!(s.rows("ret_index_operations"), 1);
}

#[test]
fn slim_document_json_batch_upsert_supports_fulltext_alias_and_replay() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(
        temp.path(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(|_| true),
        Arc::new(|_| true),
    );
    let r1 = common::source(&s.sources, "北岸客户今天审批通过了82400元预算方案", 13, UseScope::LongTerm);
    let r2 = common::source(&s.sources, "灯 确认了交付窗口并通知测试团队", 13, UseScope::LongTerm);
    let reqs = vec![
        IndexRequest {
            operation: RunId::new(),
            document_key: "batch-1".into(),
            reference: r1,
            project: Some(s.projects[0]),
            catalog_ids: s.projects.clone(),
            use_scope: UseScope::LongTerm,
            processing_epochs: Epochs { policy: 1, deletion: 1 },
        },
        IndexRequest {
            operation: RunId::new(),
            document_key: "batch-2".into(),
            reference: r2,
            project: Some(s.projects[0]),
            catalog_ids: s.projects.clone(),
            use_scope: UseScope::LongTerm,
            processing_epochs: Epochs { policy: 1, deletion: 1 },
        },
    ];
    let revs = s.index.upsert_batch(reqs.clone()).unwrap();
    assert_eq!(revs.len(), 2);
    assert_eq!(s.index.upsert_batch(reqs).unwrap(), revs);

    let stored_json: String = s
        .db
        .read_view()
        .query(|c| {
            c.query_row(
                "SELECT document_json FROM ret_search_documents WHERE document_key='batch-1'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert!(!stored_json.contains("\"tokens\""));

    let fts_hits = s
        .index
        .search(&s.query("82400元预算", Some(0), UseScope::LongTerm))
        .unwrap();
    assert_eq!(fts_hits.hits.len(), 1);
    assert_eq!(fts_hits.hits[0].document_key, "batch-1");
    assert!(fts_hits.hits[0].exact_text.contains("82400元预算"));

    let alias_hits = s
        .index
        .search(&s.query("灯", Some(0), UseScope::LongTerm))
        .unwrap();
    assert!(alias_hits.hits.iter().any(|h| h.document_key == "batch-2"));
}

#[test]
fn tiered_and_then_or_query_prioritizes_multi_term_hits_with_stopwords() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(
        temp.path(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(|_| true),
        Arc::new(|_| true),
    );
    let r_partial = common::source(
        &s.sources,
        "今天仅讨论了其他客户的报价单，不包含北岸和审批事项。",
        13,
        UseScope::LongTerm,
    );
    let r_exact = common::source(
        &s.sources,
        "北岸报价方案已经提交财务审批确认，金额待复核。",
        13,
        UseScope::LongTerm,
    );
    s.index
        .upsert_batch(vec![
            IndexRequest {
                operation: RunId::new(),
                document_key: "partial-doc".into(),
                reference: r_partial,
                project: Some(s.projects[0]),
                catalog_ids: s.projects.clone(),
                use_scope: UseScope::LongTerm,
                processing_epochs: Epochs { policy: 1, deletion: 1 },
            },
            IndexRequest {
                operation: RunId::new(),
                document_key: "exact-doc".into(),
                reference: r_exact,
                project: Some(s.projects[0]),
                catalog_ids: s.projects.clone(),
                use_scope: UseScope::LongTerm,
                processing_epochs: Epochs { policy: 1, deletion: 1 },
            },
        ])
        .unwrap();

    let hits = s
        .index
        .search(&s.query("请问 北岸 报价 的 审批", Some(0), UseScope::LongTerm))
        .unwrap();
    assert!(!hits.hits.is_empty());
    assert_eq!(hits.hits[0].document_key, "exact-doc");
}

#[test]
fn imported_folder_path_and_filename_recall_chinese_progress_question() {
    use sha2::{Digest, Sha256};

    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(
        temp.path(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(|_| true),
        Arc::new(|_| true),
    );
    let body = "本周完成12个接口越权核对，剩余3个高危项待复测。";
    let record = SourceRecord {
        schema_version: 1,
        source: SourceRef {
            device_id: DeviceId::new(),
            stream_id: StreamId::new(),
            sequence: 1,
        },
        revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
        kind: SourceKind::ImportedDocument,
        resource: memoweave_policy::Resource {
            channel: memoweave_policy::Channel::File,
            id: "folder-import-progress".into(),
        },
        display_name: "权限梳理和穿测\\本周进度.md".into(),
        mime_type: "text/markdown".into(),
        content_sha256: format!("{:x}", Sha256::digest(body.as_bytes())),
        content_bytes: body.len() as u64,
        time: TemporalContext {
            occurred: OccurrenceTime::Known { at: common::at(13) },
            captured_at: common::at(13),
            received_at: common::at(13),
            recorded_at: common::at(13),
            valid: None,
            monotonic: None,
        },
        provenance: None,
        purpose: ImportPurpose::Background,
        use_scope: UseScope::LongTerm,
        availability: SourceAvailability {
            raw: Availability::Available,
            transcript: Availability::Unavailable {
                reason: UnavailableReason::NotCollected,
            },
            excerpt: Availability::Unavailable {
                reason: UnavailableReason::Pending,
            },
            image: Availability::Unavailable {
                reason: UnavailableReason::NotCollected,
            },
        },
        processing: ProcessingState::Received,
        lifecycle: SourceLifecycle::Active,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    };
    let saved = s.sources.accept(record, body.as_bytes()).unwrap();
    let parsed = s
        .sources
        .publish_representation(
            &saved.source,
            &saved.revision,
            RepresentationView {
                source: saved.source.clone(),
                revision: saved.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::UserStatement,
                    text: body.into(),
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
    let reference = EvidenceRef {
        source: parsed.source,
        source_revision: parsed.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: body.chars().count() as u32,
        },
    };
    s.index
        .upsert(IndexRequest {
            operation: RunId::new(),
            document_key: "folder-progress-doc".into(),
            reference,
            project: None,
            catalog_ids: vec![],
            use_scope: UseScope::LongTerm,
            processing_epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
        })
        .unwrap();

    let hits = s
        .index
        .search(&s.query(
            "权限穿测与梳理工作目前进展的怎么样了？",
            None,
            UseScope::LongTerm,
        ))
        .unwrap();
    assert!(!hits.hits.is_empty(), "expected folder import hit");
    assert_eq!(hits.hits[0].document_key, "folder-progress-doc");
}
