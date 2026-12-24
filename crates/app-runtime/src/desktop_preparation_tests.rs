//! Default Root/SQLCipher/NTFS integration with explicitly authored task and
//! extraction controls. No model inference or local-generative baseline.
use super::*;
use crate::{
    native_copy_publication::CopyInputs, pi_preparation::PiPreparation, pi_query::PiQuery,
};
use memoweave_execution::{
    OutputFormat,
    copy_proof::{seal_inputs, verify_copy},
    native_files::OutputRoot,
};
use memoweave_memory::{Entity, EntityKind};
use memoweave_tasks::*;
use memoweave_understanding::{association::CatalogSnapshot, extraction::*};

fn act(root: &DesktopRoot, action: DesktopAction) -> DesktopView {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
    .unwrap()
}
fn epochs(root: &DesktopRoot) -> Epochs {
    root.profile.policy().cache_stamp().unwrap().epochs
}
fn task(root: &DesktopRoot, id: EntityId) -> Task {
    root.modules
        .tasks
        .task(id, &UseScope::LongTerm)
        .unwrap()
        .task
        .clone()
}
fn command(root: &DesktopRoot, id: EntityId, action: TaskUserAction) {
    let mut intent = TaskUserIntent {
        operation: RunId::new(),
        actor: root.profile.identity().owner,
        task: task(root, id).revision,
        use_scope: UseScope::LongTerm,
        processing_epochs: epochs(root),
        action,
    };
    let (reference, at) = root
        .user_inputs
        .publish("Authored task control", epochs(root).policy, |stamp| {
            intent.processing_epochs = stamp.clone();
            task_command_confirmation(&intent)
        })
        .unwrap();
    assert_eq!(at, intent.processing_epochs);
    root.modules
        .tasks
        .command(
            TaskUserCommand {
                intent,
                confirmation: reference,
            },
            Arc::new(|_| true),
        )
        .unwrap();
}
fn seed(root: &DesktopRoot) -> (EntityId, EvidenceRef) {
    seed_case(root, "完整", true)
}
fn seed_case(root: &DesktopRoot, region: &str, known_date: bool) -> (EntityId, EvidenceRef) {
    if !root.profile.memory_allowed(Stage::Persist) {
        act(
            root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: epochs(root).policy,
            },
        );
    }
    if root
        .modules
        .memory
        .entity_if_present(root.profile.identity().owner)
        .unwrap()
        .is_none()
    {
        act(
            root,
            DesktopAction::SetOwnerProfile {
                display_name: "Authored preparation owner".into(),
                expected_revision: None,
                expected_policy: epochs(root).policy,
            },
        );
    }
    let owner = root.profile.identity().owner;
    let project = EntityId::new();
    root.modules
        .memory
        .create_entity(
            Entity {
                id: project,
                kind: EntityKind::Project,
                name: "灯塔".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs(root),
        )
        .unwrap();
    let text = format!(
        "请你{}准备灯塔说明初稿，保存Markdown和Word，依据会话中的settings-search.md原文核对SettingsCard相关要求，另需对外交付，尚未交付。区域：{region}。{}",
        if known_date {
            "在2026年12月1日前"
        } else {
            ""
        },
        if known_date {
            ""
        } else {
            "说明必须载明确定的交付日期；交付日期尚未确定，必须先核对。"
        }
    );
    let (reference, at) = root
        .user_inputs
        .publish(
            "Authored preparation assignment",
            epochs(root).policy,
            |_| text.clone(),
        )
        .unwrap();
    let request = ExtractionRequest {
        operation_id: JobId::new(),
        primary: reference.clone(),
        use_scope: UseScope::LongTerm,
        context: ExtractionContext {
            current_user: owner,
            speaker: Some(owner),
            listener: Some(owner),
            current_project: Some(project),
            catalog_ids: vec![owner, project],
            context_evidence: vec![reference.clone()],
            existing_tasks: vec![],
        },
    };
    let catalog =
        CatalogSnapshot::read(&root.modules.memory, &request.context.catalog_ids).unwrap();
    let source = root
        .modules
        .sources
        .current(&reference.source, &UseScope::LongTerm)
        .unwrap();
    let proposals = validate_extraction(
        &request,
        &source,
        &text,
        RawExtraction {
            intent: ExtractionIntent::Assignment,
            tasks: vec![RawTaskMention {
                quote: text.clone(),
                goal_quote: "准备灯塔说明初稿".into(),
                assignee_quote: "你".into(),
                due_quote: if known_date {
                    "2026年12月1日".into()
                } else {
                    String::new()
                },
                condition_quote: String::new(),
                recipient_quote: String::new(),
                project_quote: "灯塔".into(),
                requirements_quote: "保存Markdown和Word".into(),
            }],
        },
        &catalog,
    )
    .unwrap();
    let producer = TaskRepository::new(
        root.profile.storage().module_writer("TSK").unwrap(),
        root.profile.storage().read_view(),
        root.modules.sources.clone(),
        root.modules.memory.clone(),
        root.modules.canonical.clone(),
        Arc::new(|_| true),
    );
    let receipt = producer
        .adopt(AssignmentBatch {
            operation: RunId::new(),
            current_user: owner,
            change_binding: None,
            extraction: ExtractionResult {
                operation_id: request.operation_id,
                model_identity: "authored-extraction-control-no-inference".into(),
                input: reference.clone(),
                proposals,
                catalog_revisions: catalog.revisions(),
                processing_epochs: at,
                use_scope: UseScope::LongTerm,
            },
        })
        .unwrap();
    let id = if let Some(id) = receipt.items[0].task_id {
        id
    } else {
        let candidate = receipt.items[0].candidate_id.expect("actual candidate");
        let DesktopView::TaskCandidatePreview { token, .. } = act(
            root,
            DesktopAction::PreviewTaskCandidate {
                candidate,
                decision: TaskReviewChoice::Confirm,
            },
        ) else {
            panic!("candidate preview")
        };
        let DesktopView::TaskCandidateApplied {
            task: Some(revision),
            ..
        } = act(root, DesktopAction::ApplyTaskCandidate { token })
        else {
            panic!("candidate adoption")
        };
        revision.entity_id
    };
    command(
        root,
        id,
        TaskUserAction::SetAcceptance {
            acceptance: Acceptance::Accepted,
        },
    );
    command(
        root,
        id,
        TaskUserAction::SetCompletionStandard {
            standard: CompletionStandard::UserConfirmedDelivery,
        },
    );
    (id, reference)
}
fn prepare(root: &DesktopRoot) -> (Arc<PiQuery>, Arc<PiPreparation>, RunId, RunId) {
    let query = PiQuery::new(Some(root.pi.query_services_for_test()));
    let turn = RunId::new();
    query
        .install(
            query
                .prepare(turn, 1, BuiltinScopeChoice::Automatic, &[], false)
                .unwrap(),
        )
        .unwrap();
    query.set_intent(turn, 1, true).unwrap();
    query.search("灯塔", Arc::new(|| true)).unwrap();
    let prepare = PiPreparation::new(query.clone(), root.works.clone());
    let offers = prepare.offer();
    assert_eq!(offers.as_array().unwrap().len(), 1, "{offers}");
    let token = serde_json::from_value(offers[0]["task_token"].clone()).unwrap();
    (query, prepare, turn, token)
}
fn select(
    prepare: &Arc<PiPreparation>,
    token: RunId,
    formats: Vec<OutputFormat>,
) -> Result<serde_json::Value, memoweave_agent_host::ToolError> {
    (prepare.tool().execute)(
        &serde_json::json!({"task":token,"formats":formats}),
        &|| true,
    )
}
fn save(
    root: &DesktopRoot,
    prepare: &PiPreparation,
    turn: RunId,
    id: EntityId,
    folder: &Path,
    format: OutputFormat,
) -> BuiltinArtifact {
    std::fs::create_dir_all(folder).unwrap();
    let output = OutputRoot::register(folder).unwrap();
    let bytes = match format {
        OutputFormat::Markdown => {
            b"# Authored actual draft\nA saved copy, not external delivery.".to_vec()
        }
        OutputFormat::Docx => {
            memoweave_reporting::render_docx(&memoweave_reporting::ReportAst {
                schema_version: 1,
                title: "Authored actual draft".into(),
                blocks: vec![memoweave_reporting::ReportBlock::Paragraph {
                    text: "Saved locally, not externally delivered.".into(),
                    sources: vec![],
                }],
                source_index: vec![],
            })
            .unwrap()
            .bytes
        }
    };
    let file_id = RunId::new();
    let leaf = format!(
        "draft-{}.{}",
        file_id,
        if format == OutputFormat::Markdown {
            "md"
        } else {
            "docx"
        }
    );
    let mut staged = output
        .pin()
        .unwrap()
        .create(&format!("{}.partial", file_id))
        .unwrap();
    staged.write(&bytes, &|| true).unwrap();
    staged.readback().unwrap();
    let (identity, _) = staged.commit(&leaf, &|| true).unwrap();
    let proof = verify_copy(&output, &leaf, &identity, &bytes, &|| true).unwrap();
    let binding = seal_inputs(&prepare.input_dependencies().unwrap(), &|| true)
        .unwrap()
        .sha256()
        .to_owned();
    let published = root.copy_publisher.publish(
        &proof,
        file_id,
        format,
        CopyInputs {
            project: prepare.project(),
            native_input_binding_sha256: binding.clone(),
            session: RunId::new(),
            turn,
            query_revision: 1,
            question: "Authored work request: prepare both formats, not external delivery.".into(),
            epochs: epochs(root),
            references: task(root, id)
                .sources
                .into_iter()
                .map(|r| (r, UseScope::LongTerm))
                .collect(),
            untracked_window: false,
        },
        Arc::new(|| true),
    );
    assert_eq!(published.state, "saved_copy", "{:?}", published.code);
    prepare.record_copy(file_id, format, &published);
    BuiltinArtifact {
        id: file_id,
        name: leaf,
        sha256: proof.sha256().into(),
        bytes: bytes.len() as u64,
        input_binding_sha256: Some(binding),
        publication: Some(published),
    }
}

#[test]
fn actual_default_root_projects_only_after_all_formats_and_never_completes_delivery() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let (id, _) = seed(&root);
    let (query, prepare, turn, token) = prepare(&root);
    select(
        &prepare,
        token,
        vec![OutputFormat::Markdown, OutputFormat::Docx],
    )
    .unwrap();
    let md = save(
        &root,
        &prepare,
        turn,
        id,
        &temp.path().join("exports"),
        OutputFormat::Markdown,
    );
    assert_eq!(task(&root, id).state, TaskState::Pending);
    assert!(
        root.modules
            .tasks
            .task(id, &UseScope::LongTerm)
            .unwrap()
            .stage_evidence
            .is_empty()
    );
    let docx = save(
        &root,
        &prepare,
        turn,
        id,
        &temp.path().join("exports"),
        OutputFormat::Docx,
    );
    prepare.finish(turn, true, &[md, docx], Arc::new(|| true));
    let current = root.modules.tasks.task(id, &UseScope::LongTerm).unwrap();
    assert_eq!(current.task.state, TaskState::AwaitingAcceptance);
    assert!(!current.task.outcome_known);
    assert_eq!(
        current.task.completion_standard,
        CompletionStandard::UserConfirmedDelivery
    );
    assert_eq!(current.stage_evidence.len(), 1);
    assert_eq!(prepare.view().unwrap().state, "awaiting_acceptance");
    assert!(query.context_current());
}

#[test]
fn a_partial_file_set_or_cancelled_turn_preserves_copies_without_advancing_task() {
    for cancelled in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
        let (id, _) = seed(&root);
        let (_, prepare, turn, token) = prepare(&root);
        select(
            &prepare,
            token,
            vec![OutputFormat::Markdown, OutputFormat::Docx],
        )
        .unwrap();
        let mut files = vec![save(
            &root,
            &prepare,
            turn,
            id,
            &temp.path().join("exports"),
            OutputFormat::Markdown,
        )];
        if cancelled {
            files.push(save(
                &root,
                &prepare,
                turn,
                id,
                &temp.path().join("exports"),
                OutputFormat::Docx,
            ));
        }
        prepare.finish(turn, !cancelled, &files, Arc::new(|| true));
        assert_eq!(task(&root, id).state, TaskState::Pending);
        assert!(
            root.modules
                .tasks
                .task(id, &UseScope::LongTerm)
                .unwrap()
                .stage_evidence
                .is_empty()
        );
        assert_eq!(
            std::fs::read_dir(temp.path().join("exports"))
                .unwrap()
                .count(),
            files.len()
        );
        let view = prepare.view().unwrap();
        assert_eq!(view.state, "partial");
        assert_eq!(view.retry_format.as_deref(), (!cancelled).then_some("docx"));
    }
}

#[test]
fn an_unconfirmed_format_commit_requires_reconciliation_before_retry() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let (task_id, _) = seed(&root);
    let (_, prepare, turn, token) = prepare(&root);
    (prepare.tool().execute)(
        &serde_json::json!({"task": token, "formats": [OutputFormat::Docx, OutputFormat::Markdown]}),
        &|| prepare.retry_only().is_none(),
    ).unwrap();
    let docx = save(
        &root,
        &prepare,
        turn,
        task_id,
        &temp.path().join("exports"),
        OutputFormat::Docx,
    );
    let attempt = prepare.write_attempt(OutputFormat::Markdown).unwrap();
    prepare.note_commit(attempt, OutputFormat::Markdown, true);
    // The later attempt collided before writing. The first remains unresolved.
    prepare.note_commit(attempt, OutputFormat::Markdown, true);
    prepare.note_commit(attempt, OutputFormat::Markdown, false);
    prepare.finish(turn, true, &[docx], Arc::new(|| true));
    let view = prepare.view().unwrap();
    assert_eq!(view.state, "output_unknown");
    assert_eq!(view.verified_formats, ["docx"]);
    assert!(view.retry_format.is_none());
    assert_eq!(task(&root, task_id).state, TaskState::Pending);
}

#[test]
fn retry_uses_the_same_task_and_only_the_missing_native_file() {
    use crate::pi_files::{Draft, PiFiles};
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    let temp = tempfile::tempdir().unwrap();
    let profile = temp.path().join("profile");
    let root = DesktopRoot::open(&profile, None).unwrap();
    let (task_id, _) = seed(&root);
    let (query, prepare, turn, token) = prepare(&root);
    let initial = task(&root, task_id);
    select(
        &prepare,
        token,
        vec![OutputFormat::Docx, OutputFormat::Markdown],
    )
    .unwrap();

    let session = RunId::new();
    let files = PiFiles::new(&root.profile, session).unwrap();
    let binding = prepare.clone();
    files
        .input_provider(Arc::new(move || {
            seal_inputs(&binding.input_dependencies()?, &|| true)
                .map_err(|_| memoweave_agent_host::ToolError::Stale)
        }))
        .unwrap();
    let publisher = root.copy_publisher.clone();
    let publication_scope = query.clone();
    let preparation = prepare.clone();
    let registered = root.saved_proofs.clone();
    let source_store = root.modules.sources.clone();
    let nested_reads = Arc::new(AtomicUsize::new(0));
    let publication_reads = nested_reads.clone();
    let refs = initial
        .sources
        .iter()
        .cloned()
        .map(|r| (r, UseScope::LongTerm))
        .collect::<Vec<_>>();
    let stamp = epochs(&root);
    files
        .publication_provider(Arc::new(move |proof, seal, id, format, _| {
            let scope = publication_scope.snapshot().unwrap();
            let gate = Mutex::new(());
            let reads = publication_reads.clone();
            let proofs = registered.clone();
            let sources = source_store.clone();
            let result = publisher.publish(
                proof,
                id,
                format,
                CopyInputs {
                    project: preparation.project(),
                    native_input_binding_sha256: seal.unwrap().sha256().into(),
                    session,
                    turn: scope.turn,
                    query_revision: scope.revision.try_into().unwrap(),
                    question: "Prepare two copies for an authored work item".into(),
                    epochs: stamp.clone(),
                    references: refs.clone(),
                    untracked_window: false,
                },
                Arc::new(move || {
                    let Ok(_check) = gate.try_lock() else {
                        reads.fetch_add(1, Ordering::Relaxed);
                        return false;
                    };
                    let _ = proofs.preparation_copy(id, &sources);
                    true
                }),
            );
            preparation.record_copy(id, format, &result);
            result
        }))
        .unwrap();
    let write = |format, name, text| {
        let attempt = prepare.write_attempt(format)?;
        files.create_tracked(
            Draft { format, name, text },
            epochs(&root),
            &|| true,
            &|pending| prepare.note_commit(attempt, format, pending),
        )
    };
    write(
        OutputFormat::Docx,
        "draft.docx",
        "Draft title\nAuthored draft paragraph.",
    )
    .unwrap();
    let saved = files.artifacts(&epochs(&root)).pop().unwrap();
    let output = profile.join("exports");
    let collision = output.join(files.leaf("draft.md"));
    std::fs::write(&collision, b"Existing test file").unwrap();
    assert!(write(OutputFormat::Markdown, "draft.md", "# New Markdown").is_err());
    let failed_prepare = BuiltinTurnTarget {
        turn,
        scope_revision: 1,
    };
    prepare.finish(
        turn,
        true,
        &files.artifacts(&epochs(&root)),
        Arc::new(|| true),
    );
    assert_eq!(
        prepare.view().unwrap().retry_format.as_deref(),
        Some("markdown")
    );
    assert_eq!(task(&root, task_id).revision, initial.revision);

    let saved_path = output.join(&saved.name);
    let original = std::fs::read(&saved_path).unwrap();
    std::fs::write(&saved_path, b"Test file edited after first attempt").unwrap();
    assert!(prepare.retry_plan(failed_prepare, &files).is_none());
    std::fs::write(&saved_path, &original).unwrap();
    let retry = prepare.retry_plan(failed_prepare, &files).unwrap();
    let new_turn = RunId::new();
    let mut scope = query.snapshot().unwrap();
    scope.turn = new_turn;
    query.install(scope).unwrap();
    prepare.install_retry(retry, new_turn, 1).unwrap();
    assert!(prepare.retry_plan(failed_prepare, &files).is_none());
    assert!(!prepare.permits_format(OutputFormat::Docx));
    assert!(prepare.permits_format(OutputFormat::Markdown));
    assert!(write(OutputFormat::Docx, "duplicate.docx", "Duplicate\nDraft").is_err());
    write(
        OutputFormat::Markdown,
        "recovered.md",
        "# Recovered missing format",
    )
    .unwrap();
    assert!(write(OutputFormat::Markdown, "duplicate.md", "# Duplicate").is_err());
    let outputs = files.artifacts(&epochs(&root));
    assert_eq!(outputs.len(), 2);
    assert!(
        outputs
            .iter()
            .all(|copy| files.remains_verified(copy.id, &epochs(&root)))
    );
    assert_eq!(std::fs::read(saved_path).unwrap(), original);
    assert_eq!(std::fs::read(collision).unwrap(), b"Existing test file");
    assert_eq!(std::fs::read_dir(output).unwrap().count(), 3);
    assert_eq!(nested_reads.load(Ordering::Relaxed), 0);
    prepare.finish(new_turn, true, &outputs, Arc::new(|| true));
    assert_eq!(prepare.view().unwrap().state, "awaiting_acceptance");
    assert_eq!(task(&root, task_id).state, TaskState::AwaitingAcceptance);
}

#[test]
fn forged_or_stale_task_handles_and_read_only_questions_cannot_select_preparation() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let (id, _) = seed(&root);
    let (query, prepare, turn, token) = prepare(&root);
    assert!(select(&prepare, RunId::new(), vec![OutputFormat::Markdown]).is_err());
    query.set_intent(turn, 1, false).unwrap();
    assert!(select(&prepare, token, vec![OutputFormat::Markdown]).is_err());
    query.set_intent(turn, 1, true).unwrap();
    command(&root, id, TaskUserAction::Start);
    assert!(select(&prepare, token, vec![OutputFormat::Markdown]).is_err());
    assert!(prepare.view().is_none());
}

#[test]
fn task_revision_change_after_verified_files_leaves_stage_pending() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let (id, _) = seed(&root);
    let (_, prepare, turn, token) = prepare(&root);
    select(&prepare, token, vec![OutputFormat::Markdown]).unwrap();
    assert!(prepare.target_current());
    let file = save(
        &root,
        &prepare,
        turn,
        id,
        &temp.path().join("exports"),
        OutputFormat::Markdown,
    );
    command(&root, id, TaskUserAction::Start);
    assert!(!prepare.target_current());
    let expected = task(&root, id).revision;
    prepare.finish(turn, true, &[file], Arc::new(|| true));
    assert_eq!(task(&root, id).revision, expected);
    assert_eq!(task(&root, id).state, TaskState::InProgress);
    assert_eq!(prepare.view().unwrap().state, "stage_pending");
}

#[test]
fn commit_source_guard_rejects_withdrawal_and_configuration_change_without_body_reloads() {
    for change_model in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
        let (_, reference) = seed(&root);
        let guard = crate::pi_copy_guard::CopySourceGuard::capture(
            root.profile.clone(),
            root.llm.clone(),
            root.modules.sources.clone(),
            &[(reference.clone(), UseScope::LongTerm)],
            &[],
            epochs(&root),
        )
        .unwrap();
        assert!(guard.current());
        if change_model {
            // Metadata-only model configuration; no service request or inference.
            let revision = root.llm.snapshot().unwrap().0.revision;
            root.llm
                .save(
                    revision,
                    memoweave_model_gateway::llm_settings::LlmChoice {
                        provider:
                            memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible,
                        endpoint: "http://127.0.0.1:18080/v1".into(),
                        model: "metadata-control-no-inference".into(),
                        route: memoweave_model_gateway::llm_settings::LlmRoute::Loopback,
                        ..Default::default()
                    },
                    memoweave_model_gateway::llm_settings::CredentialChange::Clear,
                )
                .unwrap();
        } else {
            assert!(
                root.delete_source(&reference.source)
                    .unwrap()
                    .local_complete
            );
        }
        assert!(!guard.current());
    }
}

#[test]
fn opaque_task_commit_tokens_detect_stage_change_without_policy_epoch_change() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let (id, _) = seed(&root);
    let (query, prepare, turn, token) = prepare(&root);
    select(&prepare, token, vec![OutputFormat::Markdown]).unwrap();
    let file = save(
        &root,
        &prepare,
        turn,
        id,
        &temp.path().join("exports"),
        OutputFormat::Markdown,
    );
    assert!(query.commit_metadata_current());
    let before = epochs(&root);
    let record = task(&root, id);
    root.modules
        .tasks
        .apply_outcome(
            TaskVerificationCommand {
                operation: RunId::new(),
                task: record.revision,
                event: file.publication.unwrap().work_event.unwrap(),
                binding_evidence: record.sources,
                coverage: CompletionCoverage::StageOnly,
                use_scope: UseScope::LongTerm,
                processing_epochs: before.clone(),
            },
            Arc::new(|_, _, e| e.event.stage == memoweave_understanding::WorkStage::SavedCopy),
        )
        .unwrap();
    assert_eq!(epochs(&root), before);
    assert!(!query.commit_metadata_current());
}

#[test]
fn verified_derived_copies_keep_tasks_recallable_only_while_every_parent_route_is_allowed() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let (id, reference) = seed(&root);
    // Only metadata/route configuration; no connection, model request or key.
    let revision = root.llm.snapshot().unwrap().0.revision;
    root.llm
        .save(
            revision,
            memoweave_model_gateway::llm_settings::LlmChoice {
                provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible,
                endpoint: "https://route-control.invalid/v1".into(),
                model: "metadata-route-control-no-inference".into(),
                route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps,
                ..Default::default()
            },
            memoweave_model_gateway::llm_settings::CredentialChange::Clear,
        )
        .unwrap();
    act(
        &root,
        DesktopAction::SetBuiltinMemoryConsent {
            enabled: true,
            expected_policy: epochs(&root).policy,
            expected_model_revision: root.llm.snapshot().unwrap().0.revision,
        },
    );
    let (query, prepare, turn, token) = prepare(&root);
    select(&prepare, token, vec![OutputFormat::Markdown]).unwrap();
    let file = save(
        &root,
        &prepare,
        turn,
        id,
        &temp.path().join("exports"),
        OutputFormat::Markdown,
    );
    prepare.finish(turn, true, std::slice::from_ref(&file), Arc::new(|| true));
    assert_eq!(task(&root, id).state, TaskState::AwaitingAcceptance);
    let source = file.publication.unwrap().source.unwrap();
    let record = root
        .modules
        .sources
        .current(&source, &UseScope::LongTerm)
        .unwrap();
    assert!(crate::desktop_pi::source_egress(
        &root.profile,
        &root.llm,
        &record
    ));
    {
        // A caller can already own the full decoded-snapshot budget. Routing
        // must retain the ordinary proof checks instead of failing on a cache.
        let pins = (0..8)
            .map(|_| {
                root.modules
                    .sources
                    .read_snapshot(
                        &reference.source,
                        &reference.source_revision,
                        &UseScope::LongTerm,
                    )
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert!(crate::desktop_pi::source_egress(
            &root.profile,
            &root.llm,
            &record
        ));
        drop(pins);
    }
    let found = query.search("灯塔", Arc::new(|| true)).unwrap();
    assert_eq!(found.context["tasks"].as_array().unwrap().len(), 1);
    let mut forged = record.clone();
    forged.content_sha256 = "0".repeat(64);
    assert!(!crate::desktop_pi::source_egress(
        &root.profile,
        &root.llm,
        &forged
    ));
    let original = root
        .modules
        .sources
        .current(&reference.source, &UseScope::LongTerm)
        .unwrap();
    let snapshot = root.profile.policy().snapshot().unwrap();
    let mut grants = snapshot.grants;
    for grant in &mut grants {
        if grant.permission == memoweave_policy::Permission::Cloud {
            grant.resources.remove(&original.resource);
        }
    }
    grants.retain(|g| !g.resources.is_empty());
    root.profile
        .policy()
        .replace_grants(
            snapshot.epochs.policy,
            grants,
            "authored-one-parent-route-withdrawal",
        )
        .unwrap();
    assert!(
        root.modules
            .sources
            .current(&source, &UseScope::LongTerm)
            .is_ok()
    );
    assert!(!crate::desktop_pi::source_egress(
        &root.profile,
        &root.llm,
        &record
    ));
    println!(
        "EXE004_DERIVED_ROUTE actual_root_sqlcipher=true protected_copy=true recalled_after_stage=true forged_copy_denied=true one_parent_withdrawal_denies=true model_called=false"
    );
}

#[test]
#[ignore = "Explicit authored task-profile producer for separate actual native Sol runs; no model inference here"]
fn prepare_actual_native_task_profiles() {
    let folder = PathBuf::from(
        std::env::var_os("MEMOWEAVE_EXE004_NATIVE_FOLDER")
            .expect("explicit isolated native folder"),
    );
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    assert!(folder.is_absolute() && folder.parent() == Some(workspace.join(".local").as_path()));
    assert!(
        folder
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("exe004-task-native-")
    );
    assert!(!folder.exists(), "retain previous producer profile");
    std::fs::create_dir(&folder).unwrap();
    let case = std::env::var("MEMOWEAVE_EXE004_CASE").unwrap();
    assert!(["complete", "same-name", "missing-date"].contains(&case.as_str()));
    let root = DesktopRoot::open(&folder.join("profile"), None).unwrap();
    let mut tasks = vec![];
    if case == "same-name" {
        tasks.push(seed_case(&root, "南区", true).0);
        tasks.push(seed_case(&root, "北区", true).0);
    } else {
        tasks.push(seed_case(&root, "完整", case != "missing-date").0);
    }
    let before = tasks
        .iter()
        .map(|id| root.modules.tasks.task(*id, &UseScope::LongTerm).unwrap())
        .collect::<Vec<_>>();
    std::fs::write(folder.join("fixture.json"),serde_json::to_vec_pretty(&serde_json::json!({"case":case,"authored_task_and_extraction_controls":true,"model_called":false,"tasks":before})).unwrap()).unwrap();
    println!(
        "EXE004_NATIVE_PROFILE actual_root_sqlcipher=true task_count={} case={} authored_extraction_control=true model_called=false",
        tasks.len(),
        case
    );
}

#[test]
fn independently_confirmed_task_survives_loss_of_its_original_assignment() {
    let temp = tempfile::tempdir().unwrap();
    let profile = temp.path().join("profile");
    let root = DesktopRoot::open(&profile, None).unwrap();
    let (id, original) = seed(&root);
    let before = task(&root, id);
    assert_eq!(before.acceptance, Acceptance::Accepted);
    assert_eq!(before.state, TaskState::Pending);
    act(
        &root,
        DesktopAction::ControlWorkTask {
            task: before.revision,
            control: memoweave_desktop::TaskControl::Complete,
            expected_policy: epochs(&root).policy,
        },
    );
    assert_eq!(task(&root, id).state, TaskState::Completed);

    let DesktopView::DataPreview { preview } = act(
        &root,
        DesktopAction::PreviewDataDeletion {
            selection: memoweave_desktop::DataDeletionSelection::Source {
                source: original.source.clone(),
                original_only: false,
            },
        },
    ) else {
        panic!("source deletion preview");
    };
    assert_eq!(preview.source_count, 1);
    let DesktopView::DataProgress { progress } =
        act(&root, DesktopAction::ApplyDataChange { token: preview.token })
    else {
        panic!("source deletion progress");
    };
    assert!(progress.read_restricted && progress.local_cleanup_complete);
    assert!(root.modules.sources.resolve(&original, &UseScope::LongTerm).is_err());
    drop(root);

    let root = DesktopRoot::open(&profile, None).unwrap();
    let DesktopView::WorkTask { task: visible } = act(&root, DesktopAction::GetWorkTask { id }) else {
        panic!("confirmed task after cold reopen");
    };
    assert_eq!(visible.id, id);
    assert_eq!(visible.state, "completed");
    assert_eq!(visible.acceptance, "accepted");
    assert_eq!(visible.title, "来源变化，待核对的任务");
    assert!(visible.requirements.is_empty() && visible.due_original.is_none());
    assert!(root.modules.sources.resolve(&original, &UseScope::LongTerm).is_err());
    println!(
        "CONFIRMED_TASK_AFTER_SOURCE_DELETE actual_root_sqlcipher=true snapshot_reopened=true local_cleanup=true retained_confirmation=true unsupported_requirements_hidden=true marker_visible=true"
    );
}

#[test]
fn warmed_copy_input_seal_rejects_text_withdrawal_without_revision_or_policy_change() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let (id, reference) = seed(&root);
    let (_query, prepare, turn, token) = prepare(&root);
    select(&prepare, token, vec![OutputFormat::Markdown]).unwrap();
    let file = save(
        &root,
        &prepare,
        turn,
        id,
        &temp.path().join("exports"),
        OutputFormat::Markdown,
    );
    let copy = file.publication.unwrap().source.unwrap();
    assert!(
        root.modules
            .sources
            .display_raw_bytes(&copy, &UseScope::LongTerm)
            .is_ok()
    );
    let before = epochs(&root);
    let original = root
        .modules
        .sources
        .current(&reference.source, &UseScope::LongTerm)
        .unwrap();
    let mut availability = original.availability;
    availability.excerpt = memoweave_ingestion::Availability::Unavailable {
        reason: memoweave_ingestion::UnavailableReason::PermissionDenied,
    };
    root.modules
        .sources
        .set_availability(&reference.source, availability)
        .unwrap();
    assert_eq!(
        root.modules
            .sources
            .current(&reference.source, &UseScope::LongTerm)
            .unwrap()
            .revision,
        reference.source_revision
    );
    assert_eq!(epochs(&root), before);
    assert!(
        root.modules
            .sources
            .display_raw_bytes(&copy, &UseScope::LongTerm)
            .is_err()
    );
}

#[test]
#[ignore = "Explicit cold default Root inspection after a separately observed native Sol run"]
fn inspect_actual_native_task_profile() {
    let folder = PathBuf::from(
        std::env::var_os("MEMOWEAVE_EXE004_NATIVE_FOLDER").expect("isolated native profile"),
    );
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    assert!(
        folder.is_absolute()
            && folder.parent() == Some(workspace.join(".local").as_path())
            && folder
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("exe004-task-native-")
    );
    let fixture: serde_json::Value =
        serde_json::from_slice(&std::fs::read(folder.join("fixture.json")).unwrap()).unwrap();
    let expected: EntityId = serde_json::from_value(serde_json::json!(
        std::env::var("MEMOWEAVE_EXE004_EXPECTED_TASK").unwrap()
    ))
    .unwrap();
    let expected_stages = std::env::var("MEMOWEAVE_EXE004_EXPECTED_STAGES")
        .map_or(1usize, |raw| raw.parse().unwrap());
    let expected_digest = std::env::var("MEMOWEAVE_EXE004_EXPECTED_SAVED_SHA256").ok();
    assert!(expected_stages > 0 && (expected_stages == 1 || expected_digest.is_some()));
    assert!(fixture["tasks"].as_array().unwrap().iter().any(|t| {
        serde_json::from_value::<EntityId>(t["task"]["task_id"].clone()).unwrap() == expected
    }));
    assert!(
        !folder.join("cold-inspection.json").exists(),
        "retain prior inspection"
    );
    let root = DesktopRoot::open(&folder.join("profile"), None).unwrap();
    let mut records = vec![];
    let mut verified_digest = None;
    for original in fixture["tasks"].as_array().unwrap() {
        let id = serde_json::from_value(original["task"]["task_id"].clone()).unwrap();
        let record = root.modules.tasks.task(id, &UseScope::LongTerm).unwrap();
        assert!(!record.task.outcome_known);
        assert_eq!(
            record.task.completion_standard,
            CompletionStandard::UserConfirmedDelivery
        );
        if id == expected {
            assert_eq!(record.task.state, TaskState::AwaitingAcceptance);
            assert_eq!(record.stage_evidence.len(), expected_stages);
            let distinct_events = record
                .stage_evidence
                .iter()
                .map(|stage| stage.event)
                .collect::<std::collections::BTreeSet<_>>();
            assert_eq!(distinct_events.len(), expected_stages);
            let event = root
                .modules
                .outcomes
                .event(
                    record.stage_evidence.last().unwrap().event,
                    &UseScope::LongTerm,
                    &epochs(&root),
                )
                .unwrap();
            assert_eq!(
                event.event.stage,
                memoweave_understanding::WorkStage::SavedCopy
            );
            assert_eq!(
                event.event.level,
                memoweave_understanding::EvidenceLevel::ToolVerified
            );
            assert_eq!(
                event.event.contribution,
                memoweave_understanding::Contribution::AgentAssisted
            );
            if let Some(expected_digest) = &expected_digest {
                let source = root
                    .modules
                    .sources
                    .current(&event.event.evidence[0].reference.source, &UseScope::LongTerm)
                    .unwrap();
                assert_eq!(&source.content_sha256, expected_digest);
                verified_digest = Some(source.content_sha256);
            }
        } else {
            assert_eq!(record.task.state, TaskState::Pending);
            assert!(record.stage_evidence.is_empty());
        }
        records.push(record);
    }
    std::fs::write(folder.join("cold-inspection.json"),serde_json::to_vec_pretty(&serde_json::json!({"actual_root_reopen":true,"model_called":false,"expected_task":expected,"tasks":records,"business_completed":false,"externally_delivered":false,"verified_saved_stage_count":expected_stages,"verified_latest_saved_copy_sha256":verified_digest})).unwrap()).unwrap();
    println!(
        "EXE004_NATIVE_COLD actual_root_sqlcipher=true selected_saved_stage={expected_stages} business_completed=false externally_delivered=false model_called=false"
    );
}

#[test]
#[ignore = "Read-only actual isolated profile query diagnosis; no model called"]
fn inspect_native_task_queries() {
    let folder = PathBuf::from(std::env::var_os("MEMOWEAVE_EXE004_NATIVE_FOLDER").unwrap());
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    assert!(
        folder.is_absolute()
            && folder.parent() == Some(workspace.join(".local").as_path())
            && folder
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("exe004-task-native-")
    );
    let root = DesktopRoot::open(&folder.join("profile"), None).unwrap();
    let mut results = vec![];
    for text in ["灯塔", "灯塔 说明 初稿", "灯塔说明初稿 项目 背景"] {
        let query = PiQuery::new(Some(root.pi.query_services_for_test()));
        let turn = RunId::new();
        query
            .install(
                query
                    .prepare(turn, 1, BuiltinScopeChoice::Automatic, &[], false)
                    .unwrap(),
            )
            .unwrap();
        query.set_intent(turn, 1, true).unwrap();
        let result = query.search(text, Arc::new(|| true)).unwrap();
        results.push(
            serde_json::json!({"query":text,"tasks":result.context["tasks"],"gaps":result.gaps}),
        );
    }
    let output = folder.join(
        std::env::var("MEMOWEAVE_EXE004_QUERY_REPORT")
            .unwrap_or_else(|_| "query-inspection.json".into()),
    );
    assert_eq!(output.parent(), Some(folder.as_path()));
    assert!(!output.exists(), "retain earlier diagnosis");
    std::fs::write(
        output,
        serde_json::to_vec_pretty(
            &serde_json::json!({"actual_default_root":true,"model_called":false,"results":results}),
        )
        .unwrap(),
    )
    .unwrap();
    println!(
        "EXE004_QUERY actual_root=true model_called=false task_counts={:?}",
        results
            .iter()
            .map(|r| r["tasks"].as_array().map_or(0, Vec::len))
            .collect::<Vec<_>>()
    );
}
