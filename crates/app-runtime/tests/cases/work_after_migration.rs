use super::ask;
use memoweave_app_runtime::{
    desktop_root::DesktopRoot,
    profile::migration::{PrimaryActivationReceipt, PrimaryMigrationTarget},
};
use memoweave_desktop::{DesktopAction, DesktopView, WorkTaskView};
use memoweave_domain::{EntityId, RevisionRef, SourceRef};
use memoweave_ingestion::SourceRecord;
use memoweave_reporting::{ReportBlock, ReportBodyVersion};
use std::path::Path;

pub(super) struct WorkFixture<'a> {
    pub directory: &'a Path,
    pub preparation: &'a PrimaryActivationReceipt,
    pub delivery: EntityId,
    pub independent_event: EntityId,
    pub denied_event: EntityId,
    pub memory: &'a memoweave_memory::ClaimRevision,
    pub tasks: [&'a RevisionRef; 2],
    pub cancelled_task: EntityId,
    pub due_original: &'a str,
    pub report: &'a ReportBodyVersion,
    pub stale_report: EntityId,
    pub method: &'a RevisionRef,
    pub delivery_source: &'a SourceRecord,
    pub transcript: &'a SourceRef,
    pub public_doc: &'a SourceRef,
}

fn task(root: &DesktopRoot, id: EntityId) -> WorkTaskView {
    let DesktopView::WorkTask { task } = ask(root, DesktopAction::GetWorkTask { id }).unwrap()
    else {
        panic!("expected a task");
    };
    task
}

fn report(root: &DesktopRoot, report: EntityId) -> Box<memoweave_desktop::ReportReaderView> {
    let DesktopView::WorkReport { report } =
        ask(root, DesktopAction::ReadWorkReport { report }).unwrap()
    else {
        panic!("expected a report");
    };
    report
}

pub(super) fn verify(fixture: WorkFixture<'_>) {
    let stable = fixture.report.revision.entity_id;
    assert_eq!(
        &PrimaryMigrationTarget::publish_activation(fixture.directory, fixture.preparation, || {
            true
        })
        .unwrap(),
        fixture.preparation,
    );
    let root = DesktopRoot::open(fixture.directory, None).unwrap();
    let policy = root.profile().policy();
    ask(
        &root,
        DesktopAction::SetOwnerProfile {
            display_name: "接收端核对人".into(),
            expected_revision: None,
            expected_policy: policy.snapshot().unwrap().epochs.policy,
        },
    )
    .unwrap();
    let native_owner = root.entity(root.profile().identity().owner).unwrap();
    assert_eq!(native_owner.entity.name, "接收端核对人");

    let DesktopView::EventDetail { detail } = ask(
        &root,
        DesktopAction::EventDetail {
            event_id: fixture.delivery,
        },
    )
    .unwrap() else {
        panic!("expected the archived delivery");
    };
    assert_eq!(detail.id, fixture.delivery);
    assert_eq!(detail.summary.as_deref(), Some("已由用户确认交付"));
    assert!(!detail.sources.is_empty());
    assert!(
        ask(
            &root,
            DesktopAction::EventDetail {
                event_id: fixture.independent_event
            }
        )
        .is_ok()
    );
    assert!(
        ask(
            &root,
            DesktopAction::EventDetail {
                event_id: fixture.denied_event
            }
        )
        .is_err()
    );
    let fact = root
        .read_memory_candidate(&fixture.memory.revision)
        .unwrap()
        .claim;
    assert_eq!(fact.revision, fixture.memory.revision);
    assert_eq!(
        serde_json::to_value(&fact.body.fields).unwrap(),
        serde_json::to_value(&fixture.memory.body.fields).unwrap(),
    );
    for expected in fixture.tasks {
        let native = task(&root, expected.entity_id);
        assert_eq!(&native.revision, expected);
        assert!(native.read_only);
    }
    assert_eq!(
        task(&root, fixture.tasks[1].entity_id)
            .due_original
            .as_deref(),
        Some(fixture.due_original)
    );
    let DesktopView::WorkQueue { tasks, .. } = ask(
        &root,
        DesktopAction::GetWorkQueue {
            task_after: None,
            candidate_after: None,
        },
    )
    .unwrap() else {
        panic!("expected the task queue");
    };
    assert_eq!(tasks.len(), fixture.tasks.len());
    assert!(tasks.iter().all(|item| item.read_only));
    assert!(
        ask(
            &root,
            DesktopAction::GetWorkTask {
                id: fixture.cancelled_task
            }
        )
        .is_err()
    );
    assert!(
        ask(
            &root,
            DesktopAction::ControlWorkTask {
                task: fixture.tasks[0].clone(),
                control: memoweave_desktop::TaskControl::Complete,
                expected_policy: policy.snapshot().unwrap().epochs.policy,
            }
        )
        .is_err()
    );
    assert_eq!(
        task(&root, fixture.tasks[0].entity_id).state,
        "awaiting_acceptance"
    );
    let DesktopView::WorkReports { reports, .. } =
        ask(&root, DesktopAction::ListWorkReports { after: None }).unwrap()
    else {
        panic!("expected the report list");
    };
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].id, stable);
    let before = report(&root, stable);
    assert_eq!(before.body, fixture.report.revision);
    assert!(before.newer_basis.is_some());
    assert!(before.markdown_revision.is_none());
    assert!(
        ask(
            &root,
            DesktopAction::ReadWorkReport {
                report: fixture.stale_report
            }
        )
        .is_err()
    );
    let DesktopView::BuiltinMethodLibrary { methods, .. } =
        ask(&root, DesktopAction::GetBuiltinMethods { after: None }).unwrap()
    else {
        panic!("expected the work method library");
    };
    assert!(methods.iter().any(|method| {
        method.revision == *fixture.method && method.state == "needs_revalidation"
    }));

    let index = fixture
        .report
        .ast
        .blocks
        .iter()
        .position(
            |block| matches!(block, ReportBlock::Paragraph { sources, .. } if !sources.is_empty()),
        )
        .unwrap();
    let DesktopView::WorkReport { report: edited } = ask(
        &root,
        DesktopAction::EditReportText {
            body: before.body.clone(),
            block: index as u32,
            text: "接收端复核已保存，保持原依据。".into(),
            expected_policy: before.policy_revision,
        },
    )
    .unwrap() else {
        panic!("expected an edited report");
    };
    assert_eq!(edited.body.number, before.body.number + 1);
    assert_eq!(report(&root, stable).body, edited.body);
    drop(root);

    let controls = fixture.directory.join(format!(
        "restore-sources-{}.aead",
        fixture.preparation.operation
    ));
    let saved = controls.with_extension("test-held");
    std::fs::rename(&controls, &saved).unwrap();
    assert!(DesktopRoot::open(fixture.directory, None).is_err());
    std::fs::rename(saved, controls).unwrap();

    let root = DesktopRoot::open(fixture.directory, None).unwrap();
    assert_eq!(report(&root, stable).body, edited.body);
    assert_eq!(
        task(&root, fixture.tasks[0].entity_id).revision,
        *fixture.tasks[0]
    );
    assert_eq!(
        root.entity(root.profile().identity().owner)
            .unwrap()
            .revision,
        native_owner.revision
    );
    let policy = root.profile().policy();
    let mut view = policy.snapshot().unwrap();
    for grant in &mut view.grants {
        if grant.resources.contains(&fixture.delivery_source.resource) {
            grant.revoked = true;
        }
    }
    policy
        .replace_grants(
            view.epochs.policy,
            view.grants,
            "revoke migrated delivery source",
        )
        .unwrap();
    assert!(
        ask(
            &root,
            DesktopAction::EventDetail {
                event_id: fixture.delivery
            }
        )
        .is_err()
    );
    assert!(
        ask(
            &root,
            DesktopAction::GetWorkTask {
                id: fixture.tasks[0].entity_id
            }
        )
        .is_err()
    );
    assert_eq!(
        task(&root, fixture.tasks[1].entity_id).revision,
        *fixture.tasks[1]
    );
    let remaining = report(&root, stable);
    assert_eq!(remaining.body, edited.body);
    assert!(remaining.newer_basis.is_none());

    assert!(
        root.delete_source(fixture.transcript)
            .unwrap()
            .local_complete
    );
    drop(root);
    let root = DesktopRoot::open(fixture.directory, None).unwrap();
    assert!(
        ask(
            &root,
            DesktopAction::EventDetail {
                event_id: fixture.independent_event
            }
        )
        .is_err()
    );
    assert!(
        ask(
            &root,
            DesktopAction::GetWorkTask {
                id: fixture.tasks[1].entity_id
            }
        )
        .is_err()
    );
    match ask(&root, DesktopAction::ReadWorkReport { report: stable }) {
        Ok(DesktopView::WorkReport { report }) => {
            assert!(report.body.number > edited.body.number);
            assert!(matches!(
                report.status,
                memoweave_desktop::ReportStatus::SourceWithdrawn
                    | memoweave_desktop::ReportStatus::NeedsRecheck
            ));
            assert!(
                !serde_json::to_string(&report.blocks)
                    .unwrap()
                    .contains("接收端复核已保存")
            );
        }
        Err(_) => {}
        Ok(_) => panic!("expected a withdrawn or reassessed report"),
    }
    assert!(
        root.read_memory_candidate(&fixture.memory.revision)
            .is_err()
    );
    assert!(root.imported_source(fixture.public_doc).is_ok());
    println!(
        "PRIMARY_ACTIVATION_WORK default_events=2 facts=1 original_tasks=2 reports=1 exact_revisions=true tasks_keep_prior_owner_and_state=true method_awaits_review=true old_output_not_local=true receiver_profile_write=true receiver_report_edit_and_cold_open=true missing_signed_controls_block_startup=true revoked_offer_keeps_independent_report=true source_deletion_withdraws_every_dependent_owner=true"
    );
}
