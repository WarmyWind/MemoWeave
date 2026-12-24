#[path = "../../memory/tests/common/mod.rs"]
mod common;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::{Entity, EntityKind, MemoryRepository};
use memoweave_model_gateway::*;
use memoweave_policy::UseScope;
use memoweave_understanding::{association::*, extraction::*};
use std::{
    collections::BTreeMap,
    sync::{Arc, atomic::AtomicBool},
};

fn catalog(memory: &MemoryRepository) -> BTreeMap<String, EntityId> {
    let mut ids = BTreeMap::new();
    for (key, name, kind) in [
        ("user", "用户", EntityKind::Person),
        ("wang", "王主任", EntityKind::Person),
        ("wang2", "王主任", EntityKind::Person),
        ("lin", "林工", EntityKind::Person),
        ("zhao", "赵经理", EntityKind::Person),
        ("chen", "陈老师", EntityKind::Person),
        ("lighthouse", "灯塔", EntityKind::Project),
        ("greenfield", "青禾", EntityKind::Project),
        ("starbridge", "星桥", EntityKind::Project),
    ] {
        let id = EntityId::new();
        memory
            .create_entity(
                Entity {
                    id,
                    kind,
                    name: name.into(),
                    scope_project: None,
                    aliases: vec![],
                    redirected_to: None,
                },
                Epochs {
                    policy: 1,
                    deletion: 1,
                },
            )
            .unwrap();
        ids.insert(key.into(), id);
    }
    ids
}
fn source_on(sources: &SourceStore, text: &str, at: Option<&str>) -> EvidenceRef {
    let original = common::source(sources, text, 13, UseScope::LongTerm);
    let mut record = sources
        .current(&original.source, &UseScope::LongTerm)
        .unwrap();
    let mut view = sources.view(&original.source, &UseScope::LongTerm).unwrap();
    record.source.stream_id = StreamId::new();
    record.revision.entity_id = EntityId::new();
    record.revision.revision_id = RevisionId::new();
    record.revision.number = 1;
    record.time.occurred = at.map_or(
        OccurrenceTime::Unknown {
            reason: UnknownTimeReason::NotProvided,
        },
        |t| OccurrenceTime::Known {
            at: TimeMark {
                utc: chrono::DateTime::parse_from_rfc3339(t).unwrap().to_utc(),
                original_timezone: "Asia/Shanghai".into(),
                uncertainty_ms: 0,
            },
        },
    );
    let received = sources.accept(record, text.as_bytes()).unwrap();
    view.source = received.source.clone();
    view.revision = received.revision.clone();
    let parsed = sources
        .publish_representation(&received.source, &received.revision, view, false)
        .unwrap();
    EvidenceRef {
        source: parsed.source,
        source_revision: parsed.revision,
        locator: original.locator,
    }
}
fn context(ids: &BTreeMap<String, EntityId>, proof: EvidenceRef) -> ExtractionContext {
    ExtractionContext {
        current_user: ids["user"],
        speaker: Some(ids["wang"]),
        listener: Some(ids["user"]),
        current_project: Some(ids["lighthouse"]),
        catalog_ids: ids.values().copied().collect(),
        context_evidence: vec![proof],
        existing_tasks: vec![],
    }
}

#[test]
fn duplicate_names_keep_candidates_and_project_aliases_do_not_override_explicit_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let (_, _, memory) = common::setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let ids = catalog(&memory);
    let mut snapshot =
        CatalogSnapshot::read(&memory, &ids.values().copied().collect::<Vec<_>>()).unwrap();
    let person = snapshot.person("王主任", None, None, None);
    assert_eq!(person.candidates.len(), 2);
    assert!(person.selected.is_none());
    assert_eq!(
        snapshot
            .project("青禾清单", "青禾", Some(ids["lighthouse"]))
            .selected,
        Some(ids["greenfield"])
    );
    snapshot
        .entries
        .iter_mut()
        .find(|e| e.entity.id == ids["greenfield"])
        .unwrap()
        .entity
        .aliases
        .push("灯塔".into());
    let project = snapshot.project("灯塔预算", "灯塔", None);
    assert!(project.selected.is_none());
    assert_eq!(project.candidates.len(), 2);
}

#[test]
fn unstated_listener_does_not_become_device_owner_and_all_fields_keep_exact_positions() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, memory) = common::setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let ids = catalog(&memory);
    let proof = common::source(&sources, "受控夹具角色见证", 13, UseScope::LongTerm);
    let mut ctx = context(&ids, proof);
    ctx.listener = None;
    let text = "王主任说：请你周五核对灯塔预算。";
    let primary = source_on(&sources, text, Some("2026-10-12T02:00:00Z"));
    let source = sources
        .current(&primary.source, &UseScope::LongTerm)
        .unwrap();
    let request = ExtractionRequest {
        operation_id: JobId::new(),
        primary: primary.clone(),
        use_scope: UseScope::LongTerm,
        context: ctx,
    };
    let raw = RawExtraction {
        intent: ExtractionIntent::Assignment,
        tasks: vec![RawTaskMention {
            quote: "请你周五核对灯塔预算。".into(),
            goal_quote: "核对灯塔预算".into(),
            assignee_quote: "你".into(),
            due_quote: "周五".into(),
            condition_quote: String::new(),
            recipient_quote: String::new(),
            project_quote: "灯塔".into(),
            requirements_quote: String::new(),
        }],
    };
    let snapshot = CatalogSnapshot::read(&memory, &request.context.catalog_ids).unwrap();
    let result = validate_extraction(&request, &source, text, raw, &snapshot).unwrap();
    assert_eq!(result[0].disposition, TaskDisposition::Review);
    assert!(result[0].assignee.selected.is_none());
    assert_eq!(
        sources
            .resolve(&result[0].goal.evidence, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_deref(),
        Some(result[0].goal.text.as_str())
    );
    assert!(!result[0].auto_complete);
}

#[test]
fn visible_titles_and_partial_text_do_not_select_files_or_grant_reads() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, _) = common::setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let proof = common::source(&sources, "预算表.docx", 13, UseScope::LongTerm);
    let make = || {
        let id = EntityId::new();
        FileObjectCandidate {
            object: id,
            revision: RevisionRef {
                entity_id: id,
                revision_id: RevisionId::new(),
                number: 1,
            },
            display_name: "预算表.docx".into(),
            evidence: vec![proof.clone()],
        }
    };
    let a = make();
    let b = make();
    for candidates in [vec![], vec![a.clone()], vec![a.clone(), b.clone()]] {
        let result = resolve_file_object("预算表.docx", proof.clone(), &candidates, None).unwrap();
        assert!(result.selected.is_none());
        assert_eq!(result.candidates.len(), candidates.len());
    }
    assert!(
        resolve_file_object("预算", proof.clone(), std::slice::from_ref(&a), None)
            .unwrap()
            .candidates
            .is_empty()
    );
    let selected = resolve_file_object(
        "预算表.docx",
        proof.clone(),
        &[a.clone(), b],
        Some((a.object, a.revision.clone())),
    )
    .unwrap();
    assert_eq!(selected.selected, Some(a.object));
    let mut stale = a.revision.clone();
    stale.number += 1;
    stale.revision_id = RevisionId::new();
    assert!(
        resolve_file_object(
            "预算表.docx",
            proof,
            std::slice::from_ref(&a),
            Some((a.object, stale))
        )
        .unwrap()
        .selected
        .is_none()
    );
}

#[test]
fn explicit_responsibility_quoted_address_and_material_versions_are_not_pronoun_deadlines() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, memory) = common::setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let ids = catalog(&memory);
    let proof = common::source(&sources, "仿真角色确认", 13, UseScope::LongTerm);
    for (text, goal, due, create, has_due) in [
        (
            "这份青禾报告交给陈老师负责，你只需知悉。",
            "青禾报告",
            "",
            false,
            false,
        ),
        (
            "会议主持对林工说“你补一下灯塔预算”。",
            "补一下灯塔预算",
            "",
            false,
            false,
        ),
        (
            "请你核对灯塔预算（12月），格式保持原样。",
            "核对灯塔预算",
            "12月",
            true,
            false,
        ),
        (
            "请你核对灯塔预算，交期（周五）已确定。",
            "核对灯塔预算",
            "周五",
            true,
            true,
        ),
        (
            "请你补齐灯塔预算说明后交我。",
            "补齐灯塔预算说明",
            "交我",
            true,
            false,
        ),
    ] {
        let primary = source_on(&sources, text, Some("2026-10-12T02:00:00Z"));
        let source = sources
            .current(&primary.source, &UseScope::LongTerm)
            .unwrap();
        let request = ExtractionRequest {
            operation_id: JobId::new(),
            primary,
            use_scope: UseScope::LongTerm,
            context: context(&ids, proof.clone()),
        };
        let raw = RawExtraction {
            intent: ExtractionIntent::Assignment,
            tasks: vec![RawTaskMention {
                quote: text.into(),
                goal_quote: goal.into(),
                assignee_quote: "你".into(),
                due_quote: due.into(),
                condition_quote: String::new(),
                recipient_quote: String::new(),
                project_quote: String::new(),
                requirements_quote: String::new(),
            }],
        };
        let result = validate_extraction(
            &request,
            &source,
            text,
            raw,
            &CatalogSnapshot::read(&memory, &request.context.catalog_ids).unwrap(),
        )
        .unwrap();
        assert_eq!(
            result[0].disposition == TaskDisposition::Create,
            create,
            "{text}"
        );
        assert_eq!(result[0].due_original.is_some(), has_due, "{text}");
    }
}

#[test]
fn late_import_dates_use_original_occurrence_and_unknown_origins_stay_reviewable() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, memory) = common::setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let ids = catalog(&memory);
    let proof = common::source(&sources, "仿真角色确认", 13, UseScope::LongTerm);
    for at in [Some("2026-10-01T02:00:00Z"), None] {
        let text = "请你明天核对灯塔预算。";
        let primary = source_on(&sources, text, at);
        let source = sources
            .current(&primary.source, &UseScope::LongTerm)
            .unwrap();
        let request = ExtractionRequest {
            operation_id: JobId::new(),
            primary,
            use_scope: UseScope::LongTerm,
            context: context(&ids, proof.clone()),
        };
        let raw = RawExtraction {
            intent: ExtractionIntent::Assignment,
            tasks: vec![RawTaskMention {
                quote: text.into(),
                goal_quote: "核对灯塔预算".into(),
                assignee_quote: "你".into(),
                due_quote: "明天".into(),
                condition_quote: String::new(),
                recipient_quote: String::new(),
                project_quote: String::new(),
                requirements_quote: String::new(),
            }],
        };
        let p = validate_extraction(
            &request,
            &source,
            text,
            raw,
            &CatalogSnapshot::read(&memory, &request.context.catalog_ids).unwrap(),
        )
        .unwrap();
        if at.is_some() {
            assert_eq!(p[0].due.primary_value(), serde_json::json!("2026-10-02"));
        } else {
            assert_eq!(p[0].disposition, TaskDisposition::Review);
            assert!(p[0].due.primary_value().is_null());
        }
    }
}

#[test]
fn existing_task_changes_remain_proposals_and_manual_dates_are_protected() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, memory) = common::setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let ids = catalog(&memory);
    let proof = common::source(&sources, "仿真角色确认", 13, UseScope::LongTerm);
    let old = common::source(
        &sources,
        "原任务为灯塔预算核对，负责人为当前用户",
        12,
        UseScope::LongTerm,
    );
    let task = EntityId::new();
    for (text, intent, owner, due, protect, expected) in [
        (
            "灯塔预算改到下周二，不是新的交办。",
            ExtractionIntent::ReviseDue,
            "",
            "下周二",
            false,
            TaskDisposition::ReviseExisting,
        ),
        (
            "灯塔预算改到下周二。",
            ExtractionIntent::ReviseDue,
            "",
            "下周二",
            true,
            TaskDisposition::Review,
        ),
        (
            "灯塔预算改由林工负责。",
            ExtractionIntent::Correction,
            "林工",
            "",
            false,
            TaskDisposition::CorrectExisting,
        ),
        (
            "灯塔预算这次不用你处理，安排已经撤销。",
            ExtractionIntent::Cancel,
            "你",
            "",
            false,
            TaskDisposition::CancelExisting,
        ),
        (
            "灯塔预算从你这里移交给陈老师，只更新负责人。",
            ExtractionIntent::Assignment,
            "你",
            "",
            false,
            TaskDisposition::Review,
        ),
    ] {
        let primary = source_on(&sources, text, Some("2026-10-12T02:00:00Z"));
        let source = sources
            .current(&primary.source, &UseScope::LongTerm)
            .unwrap();
        let mut ctx = context(&ids, proof.clone());
        ctx.existing_tasks.push(ExistingTaskHint {
            task_id: task,
            project: Some(ids["lighthouse"]),
            description: "灯塔预算核对".into(),
            evidence: vec![old.clone()],
            manual_due_protected: protect,
        });
        let request = ExtractionRequest {
            operation_id: JobId::new(),
            primary,
            use_scope: UseScope::LongTerm,
            context: ctx,
        };
        let raw = RawExtraction {
            intent,
            tasks: vec![RawTaskMention {
                quote: text.into(),
                goal_quote: "灯塔预算".into(),
                assignee_quote: owner.into(),
                due_quote: due.into(),
                condition_quote: String::new(),
                recipient_quote: String::new(),
                project_quote: "灯塔".into(),
                requirements_quote: String::new(),
            }],
        };
        let p = validate_extraction(
            &request,
            &source,
            text,
            raw,
            &CatalogSnapshot::read(&memory, &request.context.catalog_ids).unwrap(),
        )
        .unwrap();
        assert_eq!(p[0].disposition, expected, "{text}");
        assert_eq!(p[0].existing_task_candidates, vec![task]);
        assert!(!p[0].auto_complete);
    }
}

struct HookProvider {
    data: serde_json::Value,
    hook: Arc<dyn Fn() + Send + Sync>,
}
impl ModelProvider for HookProvider {
    fn capability(&self) -> Capability {
        Capability::StructuredGeneration
    }
    fn model_identity(&self) -> &str {
        "unit-contract-provider"
    }
    fn infer(&self, r: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        (self.hook)();
        Ok(InferenceResult {
            request_id: r.request_id,
            model_identity: r.model_identity.clone(),
            input_revision: r.input_revision.clone(),
            epochs: r.epochs.clone(),
            use_scope: r.use_scope.clone(),
            output: InferenceOutput::StructuredGeneration {
                data: self.data.clone(),
            },
            processing_ms: 0,
            warnings: vec![],
        })
    }
}

#[test]
fn production_extractor_rechecks_source_context_and_entity_revisions_after_inference() {
    use std::sync::atomic::Ordering;
    for failure in ["source", "context", "catalog", "gate"] {
        let temp = tempfile::tempdir().unwrap();
        let allowed = Arc::new(AtomicBool::new(true));
        let (_, sources, memory) = common::setup(temp.path(), allowed.clone());
        let memory = Arc::new(memory);
        let ids = catalog(&memory);
        let proof = common::source(&sources, "受控角色确认", 13, UseScope::LongTerm);
        let primary = source_on(&sources, "请你核对灯塔预算。", Some("2026-10-12T02:00:00Z"));
        let req = ExtractionRequest {
            operation_id: JobId::new(),
            primary: primary.clone(),
            use_scope: UseScope::LongTerm,
            context: context(&ids, proof.clone()),
        };
        let gate = Arc::new(AtomicBool::new(true));
        let g = gate.clone();
        let m = memory.clone();
        let s = sources.clone();
        let revoked = allowed.clone();
        let owner = ids["wang2"];
        let target = ids["wang"];
        let hook = Arc::new(move || match failure {
            "source" => revoked.store(false, Ordering::SeqCst),
            "context" => {
                let mut state = s
                    .current(&proof.source, &UseScope::LongTerm)
                    .unwrap()
                    .availability;
                state.excerpt = Availability::Unavailable {
                    reason: UnavailableReason::Excluded,
                };
                s.set_availability(&proof.source, state).unwrap();
            }
            "catalog" => {
                let old = m.entity(owner).unwrap();
                m.merge_entities(
                    &old.revision,
                    target,
                    Epochs {
                        policy: 1,
                        deletion: 1,
                    },
                )
                .unwrap();
            }
            "gate" => g.store(false, Ordering::SeqCst),
            _ => unreachable!(),
        });
        let provider = Arc::new(HookProvider {
            data: serde_json::json!({"intent":"assignment","tasks":[{"quote":"请你核对灯塔预算。","goal_quote":"核对灯塔预算","assignee_quote":"你","due_quote":"","condition_quote":"","recipient_quote":"","project_quote":"灯塔","requirements_quote":""}]}),
            hook,
        });
        let extractor = AssignmentExtractor::new(
            provider,
            sources,
            memory,
            Arc::new(move |_| gate.load(Ordering::SeqCst)),
        )
        .unwrap();
        assert!(
            matches!(
                extractor.extract(req),
                Err(memoweave_understanding::UnderstandingError::Unavailable)
            ),
            "{failure}"
        );
    }
}

#[test]
fn fields_outside_the_task_quote_are_not_borrowed_from_neighboring_instructions() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, memory) = common::setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let ids = catalog(&memory);
    let proof = common::source(&sources, "受控角色确认", 13, UseScope::LongTerm);
    let text = "请你核对灯塔预算。赵经理下周五整理青禾清单。";
    let primary = source_on(&sources, text, Some("2026-10-12T02:00:00Z"));
    let source = sources
        .current(&primary.source, &UseScope::LongTerm)
        .unwrap();
    let request = ExtractionRequest {
        operation_id: JobId::new(),
        primary,
        use_scope: UseScope::LongTerm,
        context: context(&ids, proof),
    };
    let raw = RawExtraction {
        intent: ExtractionIntent::Assignment,
        tasks: vec![RawTaskMention {
            quote: "请你核对灯塔预算。".into(),
            goal_quote: "整理青禾清单".into(),
            assignee_quote: "赵经理".into(),
            due_quote: "下周五".into(),
            condition_quote: String::new(),
            recipient_quote: String::new(),
            project_quote: "青禾".into(),
            requirements_quote: String::new(),
        }],
    };
    let p = validate_extraction(
        &request,
        &source,
        text,
        raw,
        &CatalogSnapshot::read(&memory, &request.context.catalog_ids).unwrap(),
    )
    .unwrap();
    assert_eq!(p[0].goal.text, "请你核对灯塔预算。");
    assert!(p[0].due_original.is_none());
    assert_eq!(p[0].project.selected, Some(ids["lighthouse"]));
    assert!(p[0].assignee.selected.is_none());
    assert_eq!(p[0].disposition, TaskDisposition::Review);
    assert_eq!(p[0].requirements.as_ref().unwrap().text, p[0].quote.text);
}

#[test]
#[ignore = "requires explicitly recorded local-model pilot outputs; not an actual inference run"]
fn recorded_model_pilot_effects_are_filtered_by_literal_roles_conditions_and_independent_outputs() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let pilot: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/understanding/extraction-pilot-v2.json")).unwrap(),
    )
    .unwrap();
    let cases: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("evals/fixtures/lighthouse/assignments.json")).unwrap(),
    )
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, memory) = common::setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let ids = catalog(&memory);
    let proof = common::source(
        &sources,
        "已核对的仿真对话角色，不代表真实声纹身份",
        13,
        UseScope::LongTerm,
    );
    let mut outcomes = vec![];
    let mut created = 0;
    let mut correct = 0;
    let mut expected = 0;
    for row in pilot["rows"].as_array().unwrap() {
        let case = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == row["id"])
            .unwrap();
        let text = case["text"].as_str().unwrap();
        let primary = source_on(&sources, text, case["occurred_at"].as_str());
        let source = sources
            .current(&primary.source, &UseScope::LongTerm)
            .unwrap();
        let mut ctx = context(&ids, proof.clone());
        ctx.speaker = case["context"]["speaker_id"].as_str().map(|s| ids[s]);
        ctx.listener = case["context"]["listener_id"].as_str().map(|s| ids[s]);
        ctx.current_project = case["context"]["current_project"].as_str().map(|s| ids[s]);
        let req = ExtractionRequest {
            operation_id: JobId::new(),
            primary,
            use_scope: UseScope::LongTerm,
            context: ctx,
        };
        let snapshot = CatalogSnapshot::read(&memory, &req.context.catalog_ids).unwrap();
        let raw: RawExtraction = serde_json::from_value(row["prediction"].clone()).unwrap();
        let proposals = validate_extraction(&req, &source, text, raw, &snapshot).unwrap();
        let n = proposals
            .iter()
            .filter(|p| p.disposition == TaskDisposition::Create)
            .count();
        let truth = case["expected"]["task_count"].as_u64().unwrap() as usize;
        expected += truth;
        created += n;
        correct += n.min(truth);
        for p in &proposals {
            assert!(!p.auto_complete);
            assert_eq!(
                sources
                    .resolve(&p.goal.evidence, &UseScope::LongTerm)
                    .unwrap()
                    .exact_text
                    .as_deref(),
                Some(p.goal.text.as_str())
            );
        }
        outcomes.push(serde_json::json!({"id":row["id"],"created":n,"expected_create":truth,"proposals":proposals}));
    }
    let precision = correct as f64 / created.max(1) as f64;
    let recall = correct as f64 / expected.max(1) as f64;
    std::fs::write(root.join("artifacts/understanding/extraction-pilot-effects.json"),serde_json::to_vec_pretty(&serde_json::json!({"cases":outcomes,"precision":precision,"recall":recall,"created":created,"expected":expected,"limits":"First 20 development templates only; recorded real local-model outputs validated by Rust, not a held-out quality or full inference-pipeline pass."})).unwrap()).unwrap();
    assert!(
        precision >= 0.95 && recall >= 0.9,
        "pilot effects precision={precision}, recall={recall}"
    );
}
