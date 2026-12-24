use super::source_fixture;
use memoweave_app_runtime::profile::LocalProfile;
use memoweave_domain::*;
use memoweave_ingestion::SourceStore;
use memoweave_memory::MemoryRepository;
use memoweave_policy::UseScope;
use memoweave_reporting::*;
use memoweave_retrieval::period_scan::PeriodScanner;
use memoweave_understanding::outcomes::{OutcomeStore, WorkEventRecord};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, Mutex},
};

pub(super) struct Reports {
    pub store: Arc<ReportRepository>,
    pub stable: ReportBodyVersion,
    pub offered: ReportBasisVersion,
    pub late: ReportBodyVersion,
    pub revoked: EntityId,
    pub original: PathBuf,
    pub output: ReportDiskVersion,
}

pub(super) fn seed(
    profile: &Arc<LocalProfile>,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    outcomes: Arc<OutcomeStore>,
    selection: &Mutex<BTreeSet<RunId>>,
    epochs: &Epochs,
    [delivery, team, denied]: [&WorkEventRecord; 3],
) -> Reports {
    let store = Arc::new(
        ReportRepository::new(
            profile.storage().module_writer("RPT").unwrap(),
            profile.storage().read_view(),
            sources.clone(),
            Arc::new(|_, _, _| true),
        )
        .unwrap()
        .with_lifecycle_authority(Arc::new(|_| true)),
    );
    let scanner = Arc::new(PeriodScanner::new(
        outcomes.clone(),
        memory,
        Arc::new(|_| true),
        {
            let profile = profile.clone();
            Arc::new(move || profile.storage().memory_seq().unwrap())
        },
    ));
    let engine = ReportEngine::new(scanner, outcomes, sources, Arc::new(|_| true));
    let sheet_for = |events: &[&WorkEventRecord]| {
        *selection.lock().unwrap() = events
            .iter()
            .map(|row| row.command.logical_action)
            .collect();
        let sheet = engine
            .enumerate(SheetRequest {
                spec: ReportSpec {
                    schema_version: 1,
                    report_id: RunId::new(),
                    question_id: RunId::new(),
                    project: None,
                    period: TimeRange {
                        start: source_fixture::at(12),
                        end: source_fixture::at(13),
                    },
                    timezone: "Asia/Shanghai".into(),
                    business_as_of: source_fixture::at(13),
                    knowledge_as_of: source_fixture::at(15),
                    audience: None,
                    instruction: "按授权选择整理复核原话".into(),
                },
                use_scope: UseScope::LongTerm,
                epochs: epochs.clone(),
                capture_gaps: vec![],
            })
            .unwrap();
        assert_eq!(
            sheet
                .facts()
                .iter()
                .map(|fact| fact.event_id)
                .collect::<BTreeSet<_>>(),
            events.iter().map(|event| event.id).collect(),
        );
        sheet
    };
    let create = |sheet: &EvidenceSheet| {
        store
            .create(
                &context(EntityId::new(), epochs, 0),
                &engine,
                sheet,
                &ReportPlan::chronological(sheet),
                source_fixture::at(15),
            )
            .unwrap()
    };
    let independent = sheet_for(&[team]);
    let stable = create(&independent);
    let late = create(&independent);
    let original = profile.directory().join("original-report-export.md");
    let format = ReportOutputFormat::Markdown;
    std::fs::write(
        &original,
        render_version(stable.current(), format).unwrap().bytes,
    )
    .unwrap();
    let verified = store
        .record_output(
            &context(
                stable.current().revision.entity_id,
                epochs,
                stable.storage_generation(),
            ),
            ReportOutputReadback::from_root_readback(
                stable.current(),
                format,
                EntityId::new(),
                &std::fs::read(&original).unwrap(),
                source_fixture::at(15),
            )
            .unwrap(),
        )
        .unwrap();
    let fresh = sheet_for(&[team, delivery]);
    let with_offer = store
        .offer_basis(
            &context(
                stable.current().revision.entity_id,
                epochs,
                verified.storage_generation(),
            ),
            &engine,
            &fresh,
            &ReportPlan::chronological(&fresh),
            source_fixture::at(15),
        )
        .unwrap();
    assert!(with_offer.has_new_facts());
    assert_eq!(with_offer.current().revision, stable.current().revision);
    let revoked = create(&sheet_for(&[denied]));
    Reports {
        store,
        stable: stable.current().clone(),
        offered: with_offer.available_basis().clone(),
        late: late.current().clone(),
        revoked: revoked.current().revision.entity_id,
        original,
        output: verified.disk_versions()[0].clone(),
    }
}

impl Reports {
    pub fn edit_after_backup(&self, sources: &SourceStore, epochs: &Epochs) -> RevisionRef {
        let id = self.late.revision.entity_id;
        let report = self.store.load(id, &UseScope::LongTerm, epochs).unwrap();
        let mut ast = report.current().ast.clone();
        ast.title = "归档之后确认的编辑".into();
        let input = report.edit_confirmation(&self.late.revision, &ast).unwrap();
        let witness = source_fixture::source(sources, &input, 16, UseScope::LongTerm);
        let updated = self
            .store
            .edit(
                &context(id, epochs, report.storage_generation()),
                ast,
                witness,
                source_fixture::at(16),
            )
            .unwrap();
        assert_eq!(
            updated.current().check_state,
            ReportCheckState::NeedsRecheck
        );
        updated.current().revision.clone()
    }
}

fn context(id: EntityId, epochs: &Epochs, expected_generation: u64) -> ReportWriteContext {
    ReportWriteContext {
        operation: JobId::new(),
        id,
        use_scope: UseScope::LongTerm,
        epochs: epochs.clone(),
        expected_generation,
    }
}
