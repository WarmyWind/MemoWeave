//! Full real-local-model evaluation. Truth labels are used only after extract().
#[path = "../../memory/tests/common/mod.rs"]
mod common;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::{Entity, EntityKind};
use memoweave_model_gateway::*;
use memoweave_policy::UseScope;
use memoweave_understanding::extraction::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Instant,
};

struct RecordingProvider {
    bound: JobBoundLocalProvider,
    last: Mutex<Option<Value>>,
}
impl ModelProvider for RecordingProvider {
    fn capability(&self) -> Capability {
        self.bound.capability()
    }
    fn model_identity(&self) -> &str {
        self.bound.model_identity()
    }
    fn request_epochs(&self, job: JobId, captured: &Epochs) -> Epochs {
        self.bound.request_epochs(job, captured)
    }
    fn infer(&self, req: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        let result = self.bound.infer(req)?;
        if let InferenceOutput::StructuredGeneration { data } = &result.output {
            *self.last.lock().unwrap() = Some(data.clone());
        }
        Ok(result)
    }
}
fn source_at(sources: &SourceStore, case: &Value) -> EvidenceRef {
    let text = case["text"].as_str().unwrap();
    let original = common::source(sources, text, 13, UseScope::LongTerm);
    let mut record = sources
        .current(&original.source, &UseScope::LongTerm)
        .unwrap();
    let mut view = sources.view(&original.source, &UseScope::LongTerm).unwrap();
    record.source = serde_json::from_value(case["source"].clone()).unwrap();
    record.revision = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    let mark = |s: &str| TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339(s).unwrap().to_utc(),
        original_timezone: case["timezone"].as_str().unwrap().into(),
        uncertainty_ms: 0,
    };
    record.time.occurred = case["occurred_at"].as_str().map_or(
        OccurrenceTime::Unknown {
            reason: UnknownTimeReason::NotProvided,
        },
        |s| OccurrenceTime::Known { at: mark(s) },
    );
    record.time.received_at = mark(case["received_at"].as_str().unwrap());
    record.time.captured_at = match &record.time.occurred {
        OccurrenceTime::Known { at } => at.clone(),
        _ => record.time.received_at.clone(),
    };
    let saved = sources.accept(record, text.as_bytes()).unwrap();
    view.source = saved.source.clone();
    view.revision = saved.revision.clone();
    let parsed = sources
        .publish_representation(&saved.source, &saved.revision, view, false)
        .unwrap();
    EvidenceRef {
        source: parsed.source,
        source_revision: parsed.revision,
        locator: original.locator,
    }
}

#[test]
#[ignore = "requires deployed Qwen GGUF, Windows AppContainer, 240 actual inferences (~15 minutes)"]
fn actual_local_model_extracts_all_authored_scenarios_through_production_port() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let fixture_bytes =
        std::fs::read(root.join("evals/fixtures/lighthouse/assignments.json")).unwrap();
    let cases: Vec<Value> = serde_json::from_slice(&fixture_bytes).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, memory) = common::setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let memory = Arc::new(memory);
    let mut ids = BTreeMap::new();
    for (key, name, kind) in [
        ("user", "当前用户", EntityKind::Person),
        ("wang", "王主任", EntityKind::Person),
        ("wang2", "王主任", EntityKind::Person),
        ("lin", "林工", EntityKind::Person),
        ("chen", "陈老师", EntityKind::Person),
        ("zhao", "赵经理", EntityKind::Person),
        ("lighthouse", "灯塔", EntityKind::Project),
        ("greenfield", "青禾", EntityKind::Project),
        ("starbridge", "星桥", EntityKind::Project),
        ("ambiguous_project", "灯塔", EntityKind::Project),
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
        ids.insert(key.to_string(), id);
    }
    let proof = common::source(
        &sources,
        "已人工给定的仿真对话角色，仅为该评测提供上下文，不是声纹识别结果",
        13,
        UseScope::LongTerm,
    );
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let verification_started = Instant::now();
    let local =
        Arc::new(LocalProvider::open(config_for_install(&root, python, "understanding")).unwrap());
    let model_verification_seconds = verification_started.elapsed().as_secs_f64();
    let limit = std::env::var("MEMOWEAVE_EXTRACTION_LIMIT")
        .ok()
        .map(|s| s.parse::<usize>().unwrap())
        .unwrap_or(cases.len());
    let output = root.join("artifacts/understanding/extraction-local-full.json");
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    let mut rows = vec![];
    for (index, case) in cases.iter().take(limit).enumerate() {
        let primary = source_at(&sources, case);
        let ctx = &case["context"];
        let mut context = ExtractionContext {
            current_user: ids["user"],
            speaker: ctx["speaker_id"].as_str().map(|s| ids[s]),
            listener: ctx["listener_id"].as_str().map(|s| ids[s]),
            current_project: ctx["current_project"].as_str().map(|s| ids[s]),
            catalog_ids: ids
                .iter()
                .filter(|(k, _)| {
                    k.as_str() != "ambiguous_project" || ctx["project_candidates"].is_array()
                })
                .map(|(_, v)| *v)
                .collect(),
            context_evidence: vec![proof.clone()],
            existing_tasks: vec![],
        };
        if let Some(existing) = ctx["existing_task"].as_object() {
            let description = existing["text"].as_str().unwrap();
            context.existing_tasks.push(ExistingTaskHint {
                task_id: serde_json::from_value(existing["id"].clone()).unwrap(),
                project: existing["project_id"].as_str().map(|s| ids[s]),
                description: description.into(),
                evidence: vec![common::source(
                    &sources,
                    description,
                    12,
                    UseScope::LongTerm,
                )],
                manual_due_protected: existing.contains_key("confirmed_due"),
            });
        }
        let job = JobId::new();
        let inputs = std::iter::once(&primary)
            .chain(&context.context_evidence)
            .chain(context.existing_tasks.iter().flat_map(|t| &t.evidence))
            .map(|e| BoundModelInput {
                source: e.source.clone(),
                revision: e.source_revision.clone(),
            })
            .collect::<Vec<_>>();
        let bound = JobBoundLocalProvider::new(
            local.clone(),
            ModelJobPermit {
                job,
                epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                use_scope: UseScope::LongTerm,
                inputs,
            },
            Arc::new(AtomicBool::new(false)),
            Arc::new(|_| true),
        )
        .unwrap();
        let provider = Arc::new(RecordingProvider {
            bound,
            last: Mutex::new(None),
        });
        let extractor = AssignmentExtractor::new(
            provider.clone(),
            sources.clone(),
            memory.clone(),
            Arc::new(|_| true),
        )
        .unwrap();
        let request = ExtractionRequest {
            operation_id: job,
            primary: primary.clone(),
            use_scope: UseScope::LongTerm,
            context,
        };
        let started = Instant::now();
        let result = extractor.extract(request.clone());
        let elapsed = started.elapsed().as_secs_f64();
        if let Ok(r) = &result {
            for p in &r.proposals {
                assert!(!p.auto_complete);
                for field in [&p.goal, &p.quote]
                    .into_iter()
                    .chain(p.due_original.iter())
                    .chain(p.requirements.iter())
                {
                    assert_eq!(
                        sources
                            .resolve(&field.evidence, &UseScope::LongTerm)
                            .unwrap()
                            .exact_text
                            .as_deref(),
                        Some(field.text.as_str())
                    );
                }
            }
        }
        let proposals = result
            .as_ref()
            .map(|r| r.proposals.clone())
            .unwrap_or_default();
        // Truth starts here. It is not included in the model request/context.
        let target_projects = case["expected"]["target_project_ids"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| {
                vec![
                    case["expected"]["project_id"].clone();
                    case["expected"]["task_count"].as_u64().unwrap() as usize
                ]
            });
        let mut remaining = target_projects
            .iter()
            .filter_map(|p| p.as_str().map(|s| ids[s]))
            .collect::<Vec<_>>();
        let creates = proposals
            .iter()
            .filter(|p| p.disposition == TaskDisposition::Create)
            .collect::<Vec<_>>();
        let expected = case["expected"]["task_count"].as_u64().unwrap() as usize;
        let mut correct = 0;
        for p in &creates {
            if p.assignee.selected == Some(ids["user"])
                && let Some(at) = remaining
                    .iter()
                    .position(|id| Some(*id) == p.project.selected)
                && correct < expected
            {
                remaining.remove(at);
                correct += 1;
            }
        }
        rows.push(json!({"id":case["id"],"group":if index<200{"repeated_development_templates"}else{"individually_authored_counterexamples"},"seconds":elapsed,"request":request,"source_record":sources.current(&primary.source,&UseScope::LongTerm).unwrap(),"catalog":memoweave_understanding::association::CatalogSnapshot::read(&memory,&request.context.catalog_ids).unwrap().entries,"raw":provider.last.lock().unwrap().clone(),"result":result.as_ref().ok(),"error":result.as_ref().err().map(|e|e.to_string()),"created":creates.len(),"correct_create":correct,"expected_create":expected,"expected":case["expected"],"text":case["text"]}));
        let report = json!({"fixture_sha256":format!("{:x}",Sha256::digest(&fixture_bytes)),"prompt_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../specs/understanding/extraction-prompt.txt"))),"validator_sha256":format!("{:x}",Sha256::digest(include_bytes!("../src/extraction.rs"))),"model_identity":local.model_identity(),"model_verification_seconds":model_verification_seconds,"runtime":"production AssignmentExtractor -> JobBoundLocalProvider -> manifest-verified LocalProvider -> native Windows AppContainer; explicit simulated roles, no automatic speaker identification", "rows":rows,"limits":"Engineer-authored labels, independent human review pending. Repeated templates and individual cases must be reported separately. Task correctness checks owner and project plus exact original spans; linguistic requirement completeness needs separate review."});
        std::fs::write(&output, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        println!(
            "case={}/{} seconds={elapsed:.3} created={} correct={correct} expected={expected} error={}",
            index + 1,
            limit,
            creates.len(),
            result.is_err()
        );
    }
    local.unload();
    assert_eq!(rows.len(), limit);
}

#[test]
#[ignore = "requires previously recorded actual local-model inference rows; validator replay, not fresh inference"]
fn recorded_full_local_predictions_use_current_literal_validator() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let path = root.join("artifacts/understanding/extraction-local-full.json");
    let mut data: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let rows = data["rows"].as_array_mut().unwrap();
    for row in rows {
        if row["raw"].is_null() {
            continue;
        }
        let request: ExtractionRequest = serde_json::from_value(row["request"].clone()).unwrap();
        let source: SourceRecord = serde_json::from_value(row["source_record"].clone()).unwrap();
        let catalog = memoweave_understanding::association::CatalogSnapshot {
            entries: serde_json::from_value(row["catalog"].clone()).unwrap(),
        };
        let started = Instant::now();
        let proposals = validate_extraction(
            &request,
            &source,
            row["text"].as_str().unwrap(),
            serde_json::from_value(row["raw"].clone()).unwrap(),
            &catalog,
        )
        .unwrap();
        row["validation_seconds"] = json!(started.elapsed().as_secs_f64());
        row["result"]["proposals"] = serde_json::to_value(proposals).unwrap();
    }
    data["runtime"] = json!(
        "Recorded actual production local-model inferences, revalidated by current Rust literal/role/date validator. No fresh inference or source/catalog lifetime check in this replay; those have separate integration tests."
    );
    data["validator_sha256"] = json!(format!(
        "{:x}",
        Sha256::digest(include_bytes!("../src/extraction.rs"))
    ));
    std::fs::write(
        root.join("artifacts/understanding/extraction-local-validated.json"),
        serde_json::to_vec_pretty(&data).unwrap(),
    )
    .unwrap();
}
