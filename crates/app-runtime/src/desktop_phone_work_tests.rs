//! Materialize one reviewed task from an actual uploaded public-audio excerpt.
use super::*;
use memoweave_tasks::{TaskRepository, assignment::AssignmentBatch};
use memoweave_understanding::{association::CatalogSnapshot, extraction::*};

#[path = "desktop_phone_work_dual_fixture.rs"]
mod dual;

#[test]
#[ignore = "the Android replay runner supplies an isolated desktop profile and processed sources"]
fn seed_phone_work_replay() {
    let request = PathBuf::from(std::env::var_os("MEMOWEAVE_PHONE_WORK_REPLAY").unwrap())
        .canonicalize().unwrap();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.local").canonicalize().unwrap();
    let directory = request.parent().unwrap();
    assert_eq!(directory.parent(), Some(workspace.as_path()));
    assert!(directory.file_name().unwrap().to_string_lossy().starts_with("phone-sync-android-"));
    assert_eq!(request.file_name().unwrap(), "phone-work-sources.json");
    let allowed: Vec<SourceRef> = serde_json::from_slice(&std::fs::read(&request).unwrap()).unwrap();
    let root = DesktopRoot::open(&directory.join("profile"), None).unwrap();
    let use_dual_replay = std::env::var("MEMOWEAVE_PHONE_WORK_DUAL_REPLAY").as_deref() == Ok("1");
    let action = |action| root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    }).unwrap();
    let epochs = || root.profile.policy().cache_stamp().unwrap().epochs;
    action(DesktopAction::SetOwnerProfile {
        display_name: "Android work replay".into(),
        expected_revision: None,
        expected_policy: epochs().policy,
    });
    let owner = root.profile.identity().owner;
    let (source, record, unit) = allowed.iter().find_map(|source| {
        let view = root.modules.sources.view(source, &UseScope::LongTerm).ok()?;
        let record = root.modules.sources.current(source, &UseScope::LongTerm).ok()?;
        if use_dual_replay && (view.units.len() != 1 || !dual::eligible_audio(&view)) {
            return None;
        }
        view.units.into_iter().find(|unit| {
            unit.text.trim().chars().count() >= if use_dual_replay { 40 } else { 4 } && unit.text.chars().count() <= 128 &&
                !unit.text.chars().any(char::is_control)
        }).map(|unit| (source.clone(), record, unit))
    }).expect("public replay produced a citable transcript");
    let reference = EvidenceRef {
        source: source.clone(),
        source_revision: record.revision.clone(),
        locator: EvidenceLocator::Text {
            unit: unit.unit,
            start_char: 0,
            end_char: u32::try_from(unit.text.chars().count()).unwrap(),
        },
    };
    let extraction = ExtractionRequest {
        operation_id: JobId::new(),
        primary: reference.clone(),
        use_scope: UseScope::LongTerm,
        context: ExtractionContext {
            current_user: owner,
            speaker: None,
            listener: Some(owner),
            current_project: None,
            catalog_ids: vec![owner],
            context_evidence: vec![],
            existing_tasks: vec![],
        },
    };
    let catalog = CatalogSnapshot::read(&root.modules.memory, &extraction.context.catalog_ids).unwrap();
    let proposals = validate_extraction(&extraction, &record, &unit.text, RawExtraction {
        intent: ExtractionIntent::SelfPlan,
        tasks: vec![RawTaskMention {
            quote: unit.text.clone(),
            goal_quote: unit.text.trim().into(),
            assignee_quote: String::new(),
            due_quote: String::new(),
            condition_quote: String::new(),
            recipient_quote: String::new(),
            project_quote: String::new(),
            requirements_quote: String::new(),
        }],
    }, &catalog).unwrap();
    let producer = TaskRepository::new(
        root.profile.storage().module_writer("TSK").unwrap(),
        root.profile.storage().read_view(),
        root.modules.sources.clone(),
        root.modules.memory.clone(),
        root.modules.canonical.clone(),
        Arc::new(|_| true),
    );
    let batch = producer.adopt(AssignmentBatch {
        operation: RunId::new(),
        current_user: owner,
        change_binding: None,
        extraction: ExtractionResult {
            operation_id: extraction.operation_id,
            model_identity: "authored-review-control-no-inference".into(),
            input: reference,
            proposals,
            catalog_revisions: catalog.revisions(),
            processing_epochs: epochs(),
            use_scope: UseScope::LongTerm,
        },
    }).unwrap();
    let candidate = batch.items[0].candidate_id.unwrap();
    let DesktopView::TaskCandidatePreview { token, .. } =
        action(DesktopAction::PreviewTaskCandidate { candidate, decision: TaskReviewChoice::Confirm })
    else {
        panic!("explicit candidate preview");
    };
    let DesktopView::TaskCandidateApplied { task: Some(revision), .. } =
        action(DesktopAction::ApplyTaskCandidate { token })
    else {
        panic!("confirmed candidate returned no task");
    };
    let dual = use_dual_replay.then(|| dual::replay(&root, &allowed, &record, revision.entity_id));
    let DesktopView::WorkTask { task } = action(DesktopAction::GetWorkTask { id: revision.entity_id }) else {
        panic!("confirmed task is missing from the desktop");
    };
    std::fs::write(
        directory.join("phone-work-seeded.json"),
        serde_json::to_vec(&serde_json::json!({ "source": source, "task": task, "dual_capture": dual })).unwrap(),
    ).unwrap();
}
