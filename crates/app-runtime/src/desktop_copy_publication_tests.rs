//! Actual default Root owners, NTFS and SQLCipher; authored request/file inputs,
//! no model inference. Native model runs are separate from these controls.
use super::*;
use crate::native_copy_publication::CopyInputs;
use memoweave_execution::{OutputFormat, copy_proof::verify_copy, native_files::OutputRoot};
use memoweave_understanding::WorkStage;

fn ask(root: &DesktopRoot, action: DesktopAction) -> DesktopView {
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
fn count(root: &DesktopRoot, table: &str) -> i64 {
    assert!(["ing_sources", "und_work_events", "mem_entities"].contains(&table));
    root.profile
        .storage()
        .read_view()
        .query(|c| c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)))
        .unwrap()
}
fn actual_copy(path: &Path) -> memoweave_execution::copy_proof::VerifiedCopy {
    actual_markdown(
        path,
        b"explicit authored copy; saved locally, never delivered",
    )
}

pub(super) fn actual_markdown(path: &Path, bytes: &[u8]) -> memoweave_execution::copy_proof::VerifiedCopy {
    std::fs::create_dir_all(path).unwrap();
    let root = OutputRoot::register(path).unwrap();
    let mut stage = root.pin().unwrap().create("owned.partial").unwrap();
    stage.write(bytes, &|| true).unwrap();
    stage.readback().unwrap();
    let (id, _) = stage.commit("copy.md", &|| true).unwrap();
    verify_copy(&root, "copy.md", &id, bytes, &|| true).unwrap()
}

#[test]
fn report_reader_and_editor_keep_real_saved_evidence_and_an_independent_new_basis() {
    use memoweave_reporting::{ReportPlan, ReportSpec, ReportWriteContext, SheetRequest};

    let keep_fixture = std::env::var_os("MEMOWEAVE_EVAL_KEEP_REPORT_PROFILE").as_deref()
        == Some(std::ffi::OsStr::new("1"));
    let temp = if keep_fixture {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap();
        let owned = workspace.join(".local");
        std::fs::create_dir_all(&owned).unwrap();
        tempfile::Builder::new()
            .prefix("report-proof-")
            .tempdir_in(owned)
            .unwrap()
    } else {
        tempfile::tempdir().unwrap()
    };
    let profile = temp.path().join("profile");
    let root = DesktopRoot::open(&profile, None).unwrap();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epochs(&root).policy,
        },
    );
    let (reference, _) = root
        .user_inputs
        .publish("报告示例原始要求", epochs(&root).policy, |_| {
            "回放用例要求核对预算并保留原始数字。".into()
        })
        .unwrap();
    let put_document = |directory: &str, bytes: &[u8]| {
        let proof = actual_markdown(&temp.path().join(directory), bytes);
        let receipt = root.copy_publisher.publish(
            &proof,
            RunId::new(),
            OutputFormat::Markdown,
            inputs(
                &root,
                RunId::new(),
                vec![(reference.clone(), UseScope::LongTerm)],
            ),
            Arc::new(|| true),
        );
        assert_eq!(receipt.state, "saved_copy", "{:?}", receipt.code);
        assert!(!receipt.temporary);
        receipt.work_event.unwrap()
    };
    let period_start = now();
    let event_id = put_document(
        "original",
        "# 工作记录\n\n拟定预算为 1200.00 元，仍需核对。\n".as_bytes(),
    );
    let knowledge = now();
    let mut period_end = knowledge.clone();
    period_end.utc += chrono::Duration::seconds(8);
    let request = SheetRequest {
        spec: ReportSpec {
            schema_version: 1,
            report_id: RunId::new(),
            question_id: RunId::new(),
            project: None,
            period: TimeRange {
                start: period_start,
                end: period_end.clone(),
            },
            timezone: "Asia/Shanghai".into(),
            business_as_of: period_end.clone(),
            knowledge_as_of: knowledge.clone(),
            audience: None,
            instruction: "核对真实文件证据、阶段和金额。".into(),
        },
        use_scope: UseScope::LongTerm,
        epochs: epochs(&root),
        capture_gaps: vec![],
    };
    let sheet = root.report_engine.enumerate(request).unwrap();
    assert_eq!(sheet.facts().len(), 1);
    assert_eq!(sheet.facts()[0].stage, WorkStage::SavedCopy);
    let id = EntityId::new();
    let context = ReportWriteContext {
        operation: JobId::new(),
        id,
        use_scope: UseScope::LongTerm,
        epochs: epochs(&root),
        expected_generation: 0,
    };
    root.modules
        .reports
        .create(
            &context,
            &root.report_engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            knowledge,
        )
        .unwrap();
    let DesktopView::WorkReport { report: initial } =
        ask(&root, DesktopAction::ReadWorkReport { report: id })
    else {
        panic!("expected report reader")
    };
    let source = initial
        .sources
        .iter()
        .find(|source| {
            source
                .quote
                .as_deref()
                .is_some_and(|text| text.contains("1200.00"))
        })
        .unwrap();
    assert_eq!(source.event, Some(event_id));
    assert!(matches!(
        ask(&root, DesktopAction::EventDetail { event_id }),
        DesktopView::EventDetail { .. }
    ));
    let (block, text) = initial
        .blocks
        .iter()
        .enumerate()
        .find_map(|(index, block)| match block {
            ReportBodyBlock::Paragraph { text, .. } if text.contains("1200.00") => {
                Some((index as u32, text.replace("1200.00", "2400.00")))
            }
            _ => None,
        })
        .unwrap();
    let DesktopView::WorkReport { report: edited } = ask(
        &root,
        DesktopAction::EditReportText {
            body: initial.body.clone(),
            block,
            text: text.clone(),
            expected_policy: initial.policy_revision,
        },
    ) else {
        panic!("expected revised report")
    };
    assert_eq!(edited.body.number, 2);
    assert!(edited.edited && matches!(edited.status, ReportStatus::NeedsRecheck));
    assert!(edited.sources.iter().any(|source| {
        source
            .quote
            .as_deref()
            .is_some_and(|text| text.contains("1200.00"))
    }));
    put_document(
        "late-input",
        "# 更新后的资料\n\n另一份核对表记录 1500.00 元。\n".as_bytes(),
    );
    let remaining = (period_end.utc - now().utc)
        .to_std()
        .expect("fixture was written during its replay period");
    std::thread::sleep(remaining + Duration::from_millis(12));
    let DesktopView::WorkReport { report: refreshed } = ask(
        &root,
        DesktopAction::RefreshReportBasis {
            report: id,
            expected_policy: epochs(&root).policy,
        },
    ) else {
        panic!("expected refreshed basis")
    };
    assert_eq!(refreshed.body, edited.body);
    assert_eq!(refreshed.newer_basis.as_ref().unwrap().number, 2);
    let saved = root
        .modules
        .reports
        .load(id, &UseScope::LongTerm, &epochs(&root))
        .unwrap();
    assert_eq!(saved.available_basis().facts.len(), 2);
    assert!(
        matches!(&refreshed.blocks[block as usize], ReportBodyBlock::Paragraph {text: actual, ..} if actual == &text)
    );
    drop(root);
    let cold = DesktopRoot::open(&profile, None).unwrap();
    let DesktopView::WorkReport { report: read } =
        ask(&cold, DesktopAction::ReadWorkReport { report: id })
    else {
        panic!("expected cold report")
    };
    assert_eq!(read.body, edited.body);
    assert!(matches!(read.status, ReportStatus::NeedsRecheck));
    assert!(
        matches!(&read.blocks[block as usize], ReportBodyBlock::Paragraph {text: actual, ..} if actual == &text)
    );
    println!(
        "UIW_REPORT_EDIT actual_root=true actual_ING_UND_RET_RPT=true source_quote_preserved=1200.00 edited_draft=2400.00 new_basis_facts=2 cold_same_rev=true status=needs_recheck"
    );
    if keep_fixture {
        drop(cold);
        let location = temp.keep();
        println!("UIW_REPORT_PROFILE={}", location.join("profile").display());
    }
}
pub(super) fn inputs(
    root: &DesktopRoot,
    session: RunId,
    references: Vec<(EvidenceRef, UseScope)>,
) -> CopyInputs {
    CopyInputs {
        project: None,
        native_input_binding_sha256: memoweave_execution::copy_proof::seal_inputs(
            &serde_json::json!({"authored_question":"save a local draft","references":references}),
            &|| true,
        )
        .unwrap()
        .sha256()
        .to_owned(),
        session,
        turn: RunId::new(),
        query_revision: 1,
        question: "Explicit authored native request: save a local draft, not delivery.".into(),
        epochs: epochs(root),
        references,
        untracked_window: false,
    }
}

#[test]
#[ignore = "the Android replay runner supplies an isolated profile and a real public import"]
fn seed_phone_timeline_replay() {
    let request = PathBuf::from(std::env::var_os("MEMOWEAVE_PHONE_TIMELINE_REPLAY").unwrap());
    let checked = request.canonicalize().unwrap();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.local").canonicalize().unwrap();
    let directory = request.parent().unwrap();
    assert_eq!(checked.parent(), Some(directory.canonicalize().unwrap().as_path()));
    assert_eq!(checked.parent().unwrap().parent(), Some(workspace.as_path()));
    assert!(directory.file_name().unwrap().to_string_lossy().starts_with("phone-sync-android-"));
    assert_eq!(request.file_name().unwrap(), "phone-timeline-source.json");
    let source: SourceRef = serde_json::from_slice(&std::fs::read(&request).unwrap()).unwrap();
    let root = DesktopRoot::open(&directory.join("profile"), None).unwrap();
    let view = root.modules.sources.view(&source, &UseScope::LongTerm).unwrap();
    let unit = view.units.iter().find(|item| !item.text.trim().is_empty()).unwrap();
    let reference = EvidenceRef {
        source,
        source_revision: view.revision.clone(),
        locator: EvidenceLocator::Text {
            unit: unit.unit.clone(),
            start_char: 0,
            end_char: unit.text.chars().count().min(128) as u32,
        },
    };
    let proof = actual_markdown(
        &directory.join("timeline-owned-output"),
        b"# Follow up on the public import\n\nAn authored replay draft for file readback.\n",
    );
    let receipt = root.copy_publisher.publish(
        &proof, RunId::new(), OutputFormat::Markdown,
        inputs(&root, RunId::new(), vec![(reference, UseScope::LongTerm)]),
        Arc::new(|| true),
    );
    assert_eq!(receipt.state, "saved_copy", "{:?}", receipt.code);
    assert!(!receipt.temporary);
    let event = root.modules.outcomes.event(receipt.work_event.unwrap(), &UseScope::LongTerm, &epochs(&root)).unwrap();
    assert_eq!(event.event.stage, WorkStage::SavedCopy);
    std::fs::write(
        directory.join("phone-timeline-seeded.json"),
        serde_json::to_vec(&serde_json::json!({"event":event.id,"source":receipt.source.unwrap()})).unwrap(),
    ).unwrap();
}

#[test]
fn default_r1_publishes_real_saved_copy_without_invented_person_and_erases_on_close() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let proof = actual_copy(&temp.path().join("exports"));
    let session = RunId::new();
    let before = [
        count(&root, "ing_sources"),
        count(&root, "und_work_events"),
        count(&root, "mem_entities"),
    ];
    let result = root.copy_publisher.publish(
        &proof,
        RunId::new(),
        OutputFormat::Markdown,
        inputs(&root, session, vec![]),
        Arc::new(|| true),
    );
    assert_eq!(result.state, "saved_copy", "{:?}", result.code);
    assert!(result.temporary);
    let source = result.source.unwrap();
    let scope = root
        .modules
        .sources
        .lifecycle_identity(&source)
        .unwrap()
        .use_scope;
    let event = root
        .modules
        .outcomes
        .event(result.work_event.unwrap(), &scope, &epochs(&root))
        .unwrap();
    assert_eq!(event.event.stage, WorkStage::SavedCopy);
    assert!(event.event.actor.is_none());
    assert_eq!(
        [
            count(&root, "ing_sources"),
            count(&root, "und_work_events"),
            count(&root, "mem_entities")
        ],
        before
    );
    assert!(root.modules.sources.current(&source, &scope).is_ok());
    assert!(root.copy_publisher.close(session));
    assert!(root.modules.sources.current(&source, &scope).is_err());
    assert!(
        root.modules
            .outcomes
            .event(event.id, &scope, &epochs(&root))
            .is_err()
    );
    assert!(temp.path().join("exports/copy.md").exists());
}

#[test]
fn long_term_source_dependency_delete_retires_saved_stage_but_preserves_user_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epochs(&root).policy,
        },
    );
    let (reference, _) = root
        .user_inputs
        .publish("Explicit copy source control", epochs(&root).policy, |_| {
            "A public fictional requirement: review 1200.50, not delivered.".into()
        })
        .unwrap();
    let proof = actual_copy(&temp.path().join("exports"));
    let result = root.copy_publisher.publish(
        &proof,
        RunId::new(),
        OutputFormat::Markdown,
        inputs(
            &root,
            RunId::new(),
            vec![(reference.clone(), UseScope::LongTerm)],
        ),
        Arc::new(|| true),
    );
    assert_eq!(result.state, "saved_copy", "{:?}", result.code);
    assert!(!result.temporary);
    let source = result.source.unwrap();
    let event = result.work_event.unwrap();
    assert!(
        root.modules
            .sources
            .current(&source, &UseScope::LongTerm)
            .is_ok()
    );
    assert_eq!(
        root.modules
            .outcomes
            .event(event, &UseScope::LongTerm, &epochs(&root))
            .unwrap()
            .event
            .stage,
        WorkStage::SavedCopy
    );
    // Re-open actual owners and protected proof storage before withdrawing the
    // original; an in-memory admission guard cannot authorize this read.
    drop(root);
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    assert!(
        root.modules
            .sources
            .current(&source, &UseScope::LongTerm)
            .is_ok()
    );
    assert_eq!(
        root.modules
            .outcomes
            .event(event, &UseScope::LongTerm, &epochs(&root))
            .unwrap()
            .event
            .stage,
        WorkStage::SavedCopy
    );
    assert!(
        root.delete_source(&reference.source)
            .unwrap()
            .local_complete
    );
    assert!(
        root.modules
            .sources
            .current(&source, &UseScope::LongTerm)
            .is_err()
    );
    assert!(
        root.modules
            .outcomes
            .event(event, &UseScope::LongTerm, &epochs(&root))
            .is_err()
    );
    assert!(temp.path().join("exports/copy.md").exists());
}

#[test]
fn shared_copy_provenance_survives_cold_open_and_withdraws_all_descendants() {
    let temp = tempfile::tempdir().unwrap();
    let profile = temp.path().join("profile");
    let root = DesktopRoot::open(&profile, None).unwrap();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epochs(&root).policy,
        },
    );
    let (original, _) = root
        .user_inputs
        .publish("Shared copy input", epochs(&root).policy, |_| {
            "Authored fixture: reconcile the 1200.50 budget estimate before distributing minutes."
                .into()
        })
        .unwrap();
    let save = |root: &DesktopRoot, directory: &str, references: Vec<EvidenceRef>| {
        let proof = actual_copy(&temp.path().join(directory));
        let started = std::time::Instant::now();
        let result = root.copy_publisher.publish(
            &proof,
            RunId::new(),
            OutputFormat::Markdown,
            inputs(
                root,
                RunId::new(),
                references
                    .into_iter()
                    .map(|r| (r, UseScope::LongTerm))
                    .collect(),
            ),
            Arc::new(|| true),
        );
        println!(
            "copy_publication case={directory} ms={:.3} state={}",
            started.elapsed().as_secs_f64() * 1_000.0,
            result.state
        );
        assert_eq!(result.state, "saved_copy", "{directory}: {:?}", result.code);
        let source = result.source.unwrap();
        let view = root
            .modules
            .sources
            .view(&source, &UseScope::LongTerm)
            .unwrap();
        let reference = EvidenceRef {
            source,
            source_revision: view.revision,
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::Text,
                start_char: 0,
                end_char: 11,
            },
        };
        (
            reference,
            result.work_event.unwrap(),
            proof.sha256().to_owned(),
        )
    };
    let first = save(&root, "first", vec![original.clone()]);
    let second = save(&root, "second", vec![original.clone(), first.0.clone()]);
    drop(root);
    let root = DesktopRoot::open(&profile, None).unwrap();
    let third = save(
        &root,
        "third",
        vec![original.clone(), first.0.clone(), second.0.clone()],
    );
    let snapshots = [("first", first), ("second", second), ("third", third)];
    for (_, (reference, event, _)) in &snapshots {
        assert!(
            root.modules
                .sources
                .resolve(reference, &UseScope::LongTerm)
                .is_ok()
        );
        assert_eq!(
            root.modules
                .outcomes
                .event(*event, &UseScope::LongTerm, &epochs(&root))
                .unwrap()
                .event
                .stage,
            WorkStage::SavedCopy
        );
    }
    assert!(root.delete_source(&original.source).unwrap().local_complete);
    for (directory, (reference, event, expected_hash)) in &snapshots {
        assert!(
            root.modules
                .sources
                .resolve(reference, &UseScope::LongTerm)
                .is_err()
        );
        assert!(
            root.modules
                .outcomes
                .event(*event, &UseScope::LongTerm, &epochs(&root))
                .is_err()
        );
        use sha2::{Digest, Sha256};
        let bytes = std::fs::read(temp.path().join(directory).join("copy.md")).unwrap();
        assert_eq!(format!("{:x}", Sha256::digest(&bytes)), *expected_hash);
    }
}

#[test]
fn temporary_source_admission_cannot_forge_an_agent_artifact_or_publish_when_cancelled() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let run = root.temporary.open_question().unwrap();
    let mut fake = crate::question_source::record(
        "explicit forged metadata control",
        root.profile.identity().device,
        Resource {
            channel: Channel::File,
            id: "managed-artifact:forged".into(),
        },
        run,
        epochs(&root),
        now(),
        "forged.md",
    );
    fake.kind = SourceKind::AgentArtifact;
    root.temporary.admit_source(&fake).unwrap();
    assert!(
        root.modules
            .sources
            .accept(fake, b"explicit forged metadata control")
            .is_err()
    );
    let proof = actual_copy(&temp.path().join("exports"));
    let result = root.copy_publisher.publish(
        &proof,
        RunId::new(),
        OutputFormat::Markdown,
        inputs(&root, RunId::new(), vec![]),
        Arc::new(|| false),
    );
    assert_eq!(result.state, "pending");
    assert!(result.work_event.is_none());
    assert_eq!(count(&root, "und_work_events"), 0);
    root.temporary.close(run).unwrap();
}

#[test]
fn existing_r1_input_scope_owns_copy_and_cleans_derived_source_and_stage() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let run = root.temporary.open_question().unwrap();
    let mut record = crate::question_source::record(
        "Explicit authored R1 input",
        root.profile.identity().device,
        Resource {
            channel: Channel::TextInput,
            id: format!("copy-control:{run}"),
        },
        run,
        epochs(&root),
        now(),
        "Authored R1 input",
    );
    record.use_scope = UseScope::RunOnly { run_id: run };
    let reference = crate::question_source::publish(
        &root.modules.sources,
        record,
        "Explicit authored R1 input",
        &|r| {
            root.temporary
                .admit_source(r)
                .map_err(|_| memoweave_desktop::error("control_scope", "scope changed"))
        },
        &|| true,
    )
    .unwrap();
    let proof = actual_copy(&temp.path().join("exports"));
    let result = root.copy_publisher.publish(
        &proof,
        RunId::new(),
        OutputFormat::Markdown,
        inputs(
            &root,
            RunId::new(),
            vec![(reference, UseScope::RunOnly { run_id: run })],
        ),
        Arc::new(|| true),
    );
    assert_eq!(result.state, "saved_copy", "{:?}", result.code);
    let source = result.source.unwrap();
    let scope = UseScope::RunOnly { run_id: run };
    assert_eq!(
        root.modules
            .sources
            .lifecycle_identity(&source)
            .unwrap()
            .use_scope,
        scope
    );
    assert!(
        root.modules
            .outcomes
            .event(result.work_event.unwrap(), &scope, &epochs(&root))
            .is_ok()
    );
    root.temporary.close(run).unwrap();
    assert!(root.modules.sources.current(&source, &scope).is_err());
    assert!(
        root.modules
            .outcomes
            .event(result.work_event.unwrap(), &scope, &epochs(&root))
            .is_err()
    );
    assert!(temp.path().join("exports/copy.md").exists());
}

#[test]
fn unregistered_window_input_cannot_confirm_a_saved_stage() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let proof = actual_copy(&temp.path().join("exports"));
    let mut input = inputs(&root, RunId::new(), vec![]);
    input.untracked_window = true;
    let result = root.copy_publisher.publish(
        &proof,
        RunId::new(),
        OutputFormat::Markdown,
        input,
        Arc::new(|| true),
    );
    assert_eq!(result.state, "pending");
    assert!(result.source.is_none() && result.work_event.is_none());
    assert_eq!(count(&root, "und_work_events"), 0);
    assert!(temp.path().join("exports/copy.md").exists());
}
