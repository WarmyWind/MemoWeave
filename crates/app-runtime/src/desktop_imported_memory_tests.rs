//! Real Root and configured Pi. Existing catalog/manual assertions are explicit
//! controls seeded through the owning MEM and native user-action APIs.
use super::*;
use crate::native_batch::FrozenBatch;
use crate::native_import::SelectedImport;
use memoweave_ingestion::{
    batch_jobs::{BatchItem, BatchItemState},
    importers::ImportWorkerClient,
};
use memoweave_memory::{
    AssertionOrigin, BusinessValidity, ClaimBody, Entity, EntityKind, FieldWitness, MemoryProposal,
    ProposalKind,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::atomic::AtomicBool, time::Instant};

fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
}
fn policy(root: &DesktopRoot) -> u64 {
    root.profile.policy().cache_stamp().unwrap().epochs.policy
}
fn epochs(root: &DesktopRoot) -> Epochs {
    root.profile.policy().cache_stamp().unwrap().epochs
}
fn count(root: &DesktopRoot, table: &str) -> i64 {
    assert!(
        [
            "mem_entities",
            "mem_claim_revisions",
            "mem_import_jobs",
            "mem_import_chunks",
            "ing_sources"
        ]
        .contains(&table)
    );
    root.profile
        .storage()
        .read_view()
        .query(|c| c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)))
        .unwrap()
}
fn project(root: &DesktopRoot, name: &str) -> EntityId {
    root.modules
        .memory
        .create_entity(
            Entity {
                id: EntityId::new(),
                kind: EntityKind::Project,
                name: name.into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs(root),
        )
        .unwrap()
        .entity
        .id
}
fn import(root: &DesktopRoot, directory: &Path) -> Vec<BatchItem> {
    let selected = root
        .stage_selected_batch(FrozenBatch::from_directory(directory).unwrap())
        .unwrap();
    ask(
        root,
        DesktopAction::AdoptImportBatch {
            batch: selected.id,
            purpose: ImportUse::Background,
            expected_policy: policy(root),
        },
    )
    .unwrap();
    let at = Instant::now();
    loop {
        let DesktopView::ImportBatchProgress { batch } = ask(
            root,
            DesktopAction::GetImportBatchProgress { batch: selected.id },
        )
        .unwrap() else {
            panic!("wrong batch")
        };
        if batch
            .items
            .iter()
            .all(|i| i.state == BatchItemState::Parsed)
        {
            return batch.items;
        }
        assert!(at.elapsed() < Duration::from_secs(120));
        std::thread::sleep(Duration::from_millis(75));
    }
}
fn manual_budget(root: &DesktopRoot, project: EntityId) -> memoweave_memory::FactView {
    let text = "明确编写的用户确认控制：FancyZones 项目已核对预算为1000.00元。";
    let (reference, epochs) = root
        .user_inputs
        .publish("用户预算确认控制", policy(root), |_| text.into())
        .unwrap();
    let result = root
        .modules
        .memory
        .confirm_user(
            MemoryProposal {
                schema_version: 1,
                proposal_id: RunId::new(),
                kind: ProposalKind::Add,
                expected_revision: None,
                corrects: None,
                candidate: ClaimBody {
                    subject: None,
                    project: Some(project),
                    predicate: "budget".into(),
                    fields: BTreeMap::from([
                        ("budget".into(), json!("1000.00")),
                        ("currency".into(), json!("元")),
                    ]),
                    valid: BusinessValidity::Unknown {
                        reason: "Authored explicit user confirmation control.".into(),
                    },
                    origin: AssertionOrigin::UserStatement,
                    confirmed_by_user: true,
                    confidence: None,
                    verifications: vec![],
                    evidence: vec![reference.clone()],
                    use_scope: UseScope::LongTerm,
                },
                witnesses: [("budget", "1000.00"), ("currency", "元")]
                    .into_iter()
                    .map(|(field, value)| FieldWitness {
                        field: field.into(),
                        evidence: reference.clone(),
                        exact_quote: text.into(),
                        literal_value: Some(value.into()),
                    })
                    .collect(),
                input_revisions: vec![reference.source_revision],
                epochs,
                producer_identity: "user-interface".into(),
            },
            now(),
        )
        .unwrap();
    root.modules
        .memory
        .read_fact(&result.revision, &UseScope::LongTerm, false)
        .unwrap()
}

#[test]
#[ignore = "actual Codex-authenticated GPT-6.1 Sol, pinned local parser and genuine public documents; authored prior catalog/manual controls"]
fn actual_configured_model_links_related_sources_and_preserves_confirmed_budget_conflicts() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let inputs = temp.path().join("inputs");
    std::fs::create_dir(&inputs).unwrap();
    let assets = [
        (
            "microsoft-PowerToys/doc/specs/FancyZones-DCR.md",
            "public-related.md",
            "a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3",
        ),
        (
            "microsoft-PowerToys/doc/specs/readme.md",
            "public-unrelated-specs.md",
            "65dd360d959d8960f19cf4415638ded2ce520e5919581c78dd878d9f6e1b5d5c",
        ),
        (
            "microsoft-terminal/doc/specs/issue-1043 - Set the initial position of the Terminal/spec.md",
            "public-unrelated-terminal.md",
            "64e0f05d8ab2e996e1a8ace33e304a43cb83af061c31e4262a25433dcfa1ece5",
        ),
    ];
    for (file, name, digest) in assets {
        let bytes = std::fs::read(workspace.join("data/public/raw").join(file)).unwrap();
        assert_eq!(format!("{:x}", Sha256::digest(&bytes)), digest);
        if name.contains("unrelated") {
            assert!(!String::from_utf8_lossy(&bytes).contains("FancyZones"));
        }
        std::fs::write(inputs.join(name), bytes).unwrap();
    }
    for (name, text) in [
        (
            "related-current.md",
            "明确编写的软件验证资料，不是真实工作。FancyZones 项目需要在切换虚拟桌面时保留现有窗口分区布局。FancyZones 项目联系人李明，仅为资料提及，身份未经用户确认。",
        ),
        (
            "unrelated-control.md",
            "明确编写的软件验证资料，不是真实工作。绿洲项目拟定预算760.00元，联系人张华。没有最终采用或已完成的证据。",
        ),
        (
            "ambiguous-control.md",
            "明确编写的软件验证资料，不是真实工作。猎户项目拟定预算900.00元。资料没有说明是哪一个同名项目，也没有最终采用证据。",
        ),
        (
            "stale-budget-v1.md",
            "明确编写的软件验证资料，不是真实工作。此文是旧版草稿。FancyZones 项目拟定预算200.00元。草稿没有记录最终采用情况。",
        ),
    ] {
        std::fs::write(inputs.join(name), text).unwrap();
    }
    std::fs::File::options()
        .write(true)
        .open(inputs.join("stale-budget-v1.md"))
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(30 * 86400))
        .unwrap();
    let parser = Arc::new(
        ImportWorkerClient::open(
            &workspace,
            std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into(),
        )
        .unwrap(),
    );
    let root =
        DesktopRoot::open_with_import_runtime(&temp.path().join("profile"), None, Some(parser))
            .unwrap();
    root.configure_pi_connection_runtime(&workspace, &workspace.join(".tools/agent-node/node.exe"))
        .unwrap();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let DesktopView::LlmSettings { settings, .. } =
        ask(&root, DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!("wrong settings")
    };
    let DesktopView::LlmSettings { settings, .. } = ask(
        &root,
        DesktopAction::SaveLlmSettings { expected_revision: settings.revision, choice: memoweave_model_gateway::llm_settings::LlmChoice { provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible, endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT").unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()), model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL").unwrap_or_else(|_| "qianfan-code-latest".into()), route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps, ..Default::default() }, credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace { secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY").unwrap_or_else(|_| "explicit-test-api-key".into()) }, secrets: None },
    )
    .unwrap() else {
        panic!("wrong settings")
    };
    let fancy = project(&root, "FancyZones");
    project(&root, "猎户项目");
    project(&root, "猎户项目");
    let manual = manual_budget(&root, fancy);
    let original_entities = count(&root, "mem_entities");
    let items = import(&root, &inputs);
    assert_eq!(items.len(), 7);
    ask(
        &root,
        DesktopAction::SetBuiltinMemoryConsent {
            enabled: true,
            expected_policy: policy(&root),
            expected_model_revision: settings.revision,
        },
    )
    .unwrap();
    let mut observed = vec![];
    let mut related_public = 0;
    let mut related_control = 0;
    let mut stale_conflicts = 0;
    let mut ambiguous = 0;
    for item in &items {
        let label = item.metadata.as_ref().unwrap().name.clone();
        let receipt = root
            .organize_imported_memory(
                &item.source,
                &item.result.as_ref().unwrap().revision,
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        assert_eq!(receipt.model, "gpt-6.1-sol");
        assert_eq!(receipt.provider, "openai_codex");
        assert!(receipt.complete);
        let mut facts = vec![];
        for revision in &receipt.revisions {
            let view = root.read_memory_candidate(revision).unwrap();
            let body = &view.claim.body;
            assert!(
                !body.confirmed_by_user && body.verifications.is_empty() && body.subject.is_none()
            );
            assert!(matches!(body.valid, BusinessValidity::Unknown { .. }));
            for witness in &body.evidence {
                assert_eq!(witness.source, item.source);
                let resolved = root
                    .modules
                    .sources
                    .resolve(witness, &UseScope::LongTerm)
                    .unwrap();
                assert!(resolved.exact_text.is_some());
            }
            if label.starts_with("public-unrelated")
                || label == "unrelated-control.md"
                || label == "ambiguous-control.md"
            {
                assert!(body.project.is_none());
            }
            if body.project == Some(fancy) {
                if label == "public-related.md" {
                    related_public += 1
                }
                if label == "related-current.md" {
                    related_control += 1
                }
            }
            if label == "ambiguous-control.md"
                && body.fields.get("project_name") == Some(&json!("猎户项目"))
            {
                ambiguous += 1;
                assert!(body.project.is_none())
            }
            if label == "stale-budget-v1.md" && view.claim.change == ProposalKind::Conflict {
                assert_eq!(view.claim.supersedes, Some(manual.claim.revision.clone()));
                stale_conflicts += 1;
            }
            facts.push(view);
        }
        assert_eq!(count(&root, "mem_entities"), original_entities);
        observed.push(json!({"label":label,"receipt":receipt,"facts":facts}));
        println!(
            "MEMORY_QUALITY_SOURCE {}",
            observed.last().unwrap()["label"]
        );
        std::fs::create_dir_all(workspace.join("artifacts/memory")).unwrap();
        std::fs::write(workspace.join("artifacts/memory/association-observed.json"),serde_json::to_vec_pretty(&json!({"actual_default_root":true,"actual_model":"gpt-6.1-sol","prior_catalog_and_manual_are_authored":true,"sources":observed,"related_public":related_public,"related_control":related_control,"stale_conflicts":stale_conflicts,"ambiguous":ambiguous})).unwrap()).unwrap();
    }
    assert!(
        related_public > 0,
        "Public related document produced no evidence-backed link to its existing project"
    );
    assert!(related_control > 0);
    assert!(ambiguous > 0);
    assert!(
        stale_conflicts > 0,
        "Old-version imported budget was not flagged against the confirmed fact"
    );
    assert_eq!(
        root.modules
            .memory
            .head_revision(manual.claim.revision.entity_id, &UseScope::LongTerm)
            .unwrap(),
        manual.claim.revision
    );
    assert_eq!(
        root.read_memory_candidate(&manual.claim.revision)
            .unwrap()
            .claim
            .body
            .fields["budget"],
        "1000.00"
    );
    let accepted_revisions = observed
        .iter()
        .flat_map(|source| source["receipt"]["revisions"].as_array().unwrap())
        .map(|value| serde_json::from_value::<RevisionRef>(value.clone()).unwrap())
        .collect::<Vec<_>>();
    drop(root);
    let cold = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    assert_eq!(count(&cold, "mem_entities"), original_entities);
    assert_eq!(
        cold.modules
            .memory
            .head_revision(manual.claim.revision.entity_id, &UseScope::LongTerm)
            .unwrap(),
        manual.claim.revision
    );
    for revision in &accepted_revisions {
        let fact = cold.read_memory_candidate(revision).unwrap();
        assert!(!fact.claim.body.confirmed_by_user);
        for reference in &fact.claim.body.evidence {
            assert!(
                cold.modules
                    .sources
                    .resolve(reference, &UseScope::LongTerm)
                    .unwrap()
                    .exact_text
                    .is_some()
            );
        }
    }
    assert_eq!(
        cold.read_memory_candidate(&manual.claim.revision)
            .unwrap()
            .claim
            .body
            .fields["budget"],
        "1000.00"
    );
    std::fs::write(workspace.join("artifacts/memory/association-observed.json"),serde_json::to_vec_pretty(&json!({"actual_default_root":true,"actual_model":"gpt-6.1-sol","prior_catalog_and_manual_are_authored":true,"sources":observed,"related_public":related_public,"related_control":related_control,"stale_conflicts":stale_conflicts,"ambiguous":ambiguous,"canonical_entities_unchanged":original_entities,"confirmed_budget":"1000.00","cold_reopen_candidates_and_evidence":accepted_revisions.len(),"complete":true})).unwrap()).unwrap();
}

#[test]
#[ignore = "actual default Root, public document and local parser; no model requests are authorized"]
fn actual_memory_off_and_this_question_imports_never_create_long_term_facts_or_cross_run_reuse() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let public = workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md");
    assert_eq!(
        format!("{:x}", Sha256::digest(std::fs::read(&public).unwrap())),
        "a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3"
    );
    let parser = Arc::new(
        ImportWorkerClient::open(
            &workspace,
            std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into(),
        )
        .unwrap(),
    );
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(temp.path(), None, Some(parser)).unwrap();
    root.configure_pi_connection_runtime(&workspace, &workspace.join(".tools/agent-node/node.exe"))
        .unwrap();
    let DesktopView::LlmSettings { settings, .. } =
        ask(&root, DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!("wrong settings")
    };
    let DesktopView::LlmSettings { settings, .. } = ask(
        &root,
        DesktopAction::SaveLlmSettings { expected_revision: settings.revision, choice: memoweave_model_gateway::llm_settings::LlmChoice { provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible, endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT").unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()), model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL").unwrap_or_else(|_| "qianfan-code-latest".into()), route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps, ..Default::default() }, credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace { secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY").unwrap_or_else(|_| "explicit-test-api-key".into()) }, secrets: None },
    )
    .unwrap() else {
        panic!("wrong settings")
    };
    assert!(!root.profile.memory_allowed(Stage::Persist));
    assert!(matches!(
        ask(&root, DesktopAction::GetBuiltinAgentStatus {}).unwrap(),
        DesktopView::BuiltinAgentStatus { ready:true, model:Some(model), .. } if model == "gpt-6.1-sol"
    ));
    let empty = |root: &DesktopRoot| {
        for table in [
            "mem_entities",
            "mem_claim_revisions",
            "mem_import_jobs",
            "mem_import_chunks",
            "ing_sources",
        ] {
            assert_eq!(
                count(root, table),
                0,
                "Unexpected persistent content in {table}"
            );
        }
        assert_eq!(
            std::fs::read_dir(root.profile.directory().join("blobs"))
                .unwrap()
                .count(),
            0
        );
    };
    let selected = root
        .stage_selected_import(SelectedImport::open(&public).unwrap())
        .unwrap();
    assert!(
        ask(
            &root,
            DesktopAction::AdoptImportFile {
                id: selected.id,
                purpose: ImportUse::Background,
                expected_policy: policy(&root)
            }
        )
        .is_err()
    );
    empty(&root);
    let selected = root
        .stage_selected_import(SelectedImport::open(&public).unwrap())
        .unwrap();
    let DesktopView::ImportAdopted { adoption } = ask(
        &root,
        DesktopAction::AdoptImportFile {
            id: selected.id,
            purpose: ImportUse::ThisQuestion,
            expected_policy: policy(&root),
        },
    )
    .unwrap() else {
        panic!("wrong import")
    };
    assert_eq!(adoption.state, "temporary_parsed");
    let (record, view) = root.temporary_import_source(selected.id).unwrap();
    assert!(!view.units.is_empty());
    assert!(
        matches!(record.use_scope, UseScope::RunOnly { run_id } if Some(run_id) == adoption.temporary_run)
    );
    assert!(root.imported_source(&record.source).is_err());
    assert_eq!(
        root.organize_imported_memory(
            &record.source,
            &record.revision,
            Arc::new(AtomicBool::new(false))
        )
        .unwrap_err()
        .code,
        "memory_model_permission_required"
    );
    empty(&root);
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    ask(
        &root,
        DesktopAction::SetBuiltinMemoryConsent {
            enabled: true,
            expected_policy: policy(&root),
            expected_model_revision: settings.revision,
        },
    )
    .unwrap();
    // Even an otherwise configured/authorized LTM model cannot promote an R1 source.
    assert_eq!(
        root.organize_imported_memory(
            &record.source,
            &record.revision,
            Arc::new(AtomicBool::new(false))
        )
        .unwrap_err()
        .code,
        "memory_organization_failed"
    );
    assert!(root.imported_source(&record.source).is_err());
    assert!(
        ask(
            &root,
            DesktopAction::AdoptImportFile {
                id: selected.id,
                purpose: ImportUse::Background,
                expected_policy: policy(&root)
            }
        )
        .is_err()
    );
    empty(&root);
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: false,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    assert!(root.temporary_import_source(selected.id).is_ok());
    ask(
        &root,
        DesktopAction::CloseTemporaryImport { id: selected.id },
    )
    .unwrap();
    assert!(root.temporary_import_source(selected.id).is_err());
    empty(&root);
    let next = root
        .stage_selected_import(SelectedImport::open(&public).unwrap())
        .unwrap();
    ask(
        &root,
        DesktopAction::AdoptImportFile {
            id: next.id,
            purpose: ImportUse::ThisQuestion,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    assert!(root.temporary_import_source(next.id).is_ok());
    drop(root);
    let cold = DesktopRoot::open(temp.path(), None).unwrap();
    assert!(cold.temporary_import_source(next.id).is_err());
    assert!(cold.imported_source(&record.source).is_err());
    empty(&cold);
    std::fs::create_dir_all(workspace.join("artifacts/memory")).unwrap();
    std::fs::write(workspace.join("artifacts/memory/run-only-observed.json"), serde_json::to_vec_pretty(&json!({"actual_default_root":true,"actual_local_parser":true,"public_document_sha256":"a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3","configured_model":"gpt-6.1-sol","memory_off_background_denied":true,"temporary_document_parsed":true,"long_term_model_cannot_promote_run_only":true,"memory_entities_revisions_jobs_chunks_and_sources":0,"persistent_blob_files":0,"explicit_close_and_owner_drop_deny_cross_run_read":true,"actual_model_requests":0,"complete_agent_attachment_workflow":false})).unwrap()).unwrap();
}
