use super::source_fixture;
use memoweave_app_runtime::profile::{LocalProfile, migration::RebuiltSources};
use memoweave_domain::*;
use memoweave_ingestion::{EvidenceRef, SourceStore};
use memoweave_policy::UseScope;
use memoweave_procedures::{lifecycle::ProcedureLifecycle, *};
use memoweave_understanding::outcomes::WorkEventRecord;
use std::{io::ErrorKind, sync::Arc};

pub(super) const STEP: &str = "核对来源";
pub(super) const EXCEPTION: &str = "缺少输入文件";

pub(super) struct Methods {
    pub derived: MethodChangeReceipt,
    pub independent: MethodChangeReceipt,
    pub unadopted: EntityId,
    pub examples: [ExampleRecord; 3],
    pub extra_sources: [EvidenceRef; 3],
}

pub(super) fn seed(
    profile: &LocalProfile,
    sources: Arc<SourceStore>,
    epochs: &Epochs,
    normal: [(&WorkEventRecord, EvidenceRef); 2],
    exception: EvidenceRef,
) -> (Methods, Arc<ProcedureLifecycle>, Arc<MethodRepository>) {
    let scope = UseScope::LongTerm;
    let normal_witnesses = normal
        .iter()
        .map(|(event, _)| (event.id, event.occurred.clone()))
        .collect::<Vec<_>>();
    let missing = profile.directory().join("absent-procedure-test-input.md");
    let attempt = RunId::new();
    let examples = Arc::new(ExampleRepository::new(
        profile.storage().module_writer("PRC").unwrap(),
        profile.storage().read_view(),
        sources.clone(),
        Arc::new(move |input: &ExampleInput| {
            if let [id] = input.event_ids.as_slice()
                && let Some((_, occurred)) = normal_witnesses.iter().find(|(event, _)| event == id)
            {
                return Ok(ExampleWitness {
                    logical_instance: format!("work-event:{id}"),
                    kind: ExampleKind::ExecutedNormal,
                    occurred: occurred.clone(),
                    native_attempt: None,
                });
            }
            if input.event_ids.is_empty()
                && std::fs::File::open(&missing)
                    .is_err_and(|error| error.kind() == ErrorKind::NotFound)
            {
                return Ok(ExampleWitness {
                    logical_instance: format!("native-preparation:{attempt}"),
                    kind: ExampleKind::ExecutedException,
                    occurred: OccurrenceTime::Known {
                        at: source_fixture::at(15),
                    },
                    native_attempt: Some(attempt),
                });
            }
            Err(ProcedureError::Unavailable)
        }),
        Arc::new(|_| true),
        Arc::new(|| source_fixture::at(15)),
    ));
    let record = |event: Option<EntityId>, evidence: &EvidenceRef| {
        examples
            .record(ExampleInput {
                operation: JobId::new(),
                event_ids: event.into_iter().collect(),
                evidence: vec![evidence.clone()],
                parameters: vec![],
                use_scope: scope.clone(),
                epochs: epochs.clone(),
            })
            .unwrap()
    };
    let example_rows = [
        record(Some(normal[0].0.id), &normal[0].1),
        record(Some(normal[1].0.id), &normal[1].1),
        record(None, &exception),
    ];
    let store = Arc::new(MethodRepository::new(
        profile.storage().module_writer("PRC").unwrap(),
        profile.storage().read_view(),
        examples.clone(),
        sources.clone(),
        Arc::new(|_, _, _| true),
        Arc::new(|| source_fixture::at(15)),
    ));
    let draft = ProcedureDraft {
        schema_version: 1,
        title: "资料来源核对".into(),
        scope: MethodScope {
            project: None,
            audience: None,
            purpose: "work_memory".into(),
        },
        parameters: vec![],
        steps: vec![MethodStep {
            key: "check_source".into(),
            instruction: STEP.into(),
            inputs: vec![],
            outputs: vec![],
            verification: "核对原句".into(),
            evidence: vec![normal[0].1.clone(), normal[1].1.clone()],
        }],
        prerequisites: vec![],
        exceptions: vec![MethodException {
            condition: EXCEPTION.into(),
            response: "先确认来源".into(),
            reason: None,
            evidence: vec![exception],
        }],
        versions: vec![],
        unknowns: vec![],
        use_scope: scope.clone(),
    };
    let save = |draft| {
        let candidate = Procedure::candidate(draft, source_fixture::at(15)).unwrap();
        let id = candidate.revision.entity_id;
        examples
            .save_candidate(
                JobId::new(),
                MethodExtractionResult {
                    candidate,
                    examples: example_rows.iter().map(|row| row.id).collect(),
                    independent_executed_instances: 3,
                    model_identity: "authored-migration-method-fixture".into(),
                    processing_epochs: epochs.clone(),
                },
                epochs,
            )
            .unwrap();
        id
    };
    let unadopted = save(draft.clone());
    let adopted = save(draft.clone());
    let adopted = store
        .adopt_candidate(JobId::new(), adopted, &scope, epochs)
        .unwrap();
    let confirm = |method: Procedure| {
        let proof =
            source_fixture::source(&sources, &method.confirmation_text(), 15, scope.clone());
        let receipt = store
            .change(MethodChange {
                operation: JobId::new(),
                expected: method.revision,
                use_scope: scope.clone(),
                epochs: epochs.clone(),
                action: MethodChangeAction::Confirm {
                    proof: proof.clone(),
                },
            })
            .unwrap();
        (receipt, proof)
    };
    let (derived, derived_proof) = confirm(adopted.procedure);
    let mut definition = draft;
    definition.title = "独立讲解的资料准备方法".into();
    definition.steps[0].evidence.clear();
    definition.exceptions.clear();
    let explanation = MethodExplanation {
        operation: JobId::new(),
        method: EntityId::new(),
        expected: None,
        definition,
    };
    let statement = source_fixture::source(
        &sources,
        &MethodRepository::explanation_text(&explanation).unwrap(),
        15,
        scope.clone(),
    );
    let explained = store
        .explain(explanation, statement.clone(), epochs)
        .unwrap();
    let (independent, independent_proof) = confirm(explained.procedure);
    (
        Methods {
            derived,
            independent,
            unadopted,
            examples: example_rows,
            extra_sources: [derived_proof, statement, independent_proof],
        },
        Arc::new(ProcedureLifecycle::new(
            examples,
            store.clone(),
            Arc::new(|_| true),
        )),
        store,
    )
}

impl Methods {
    pub(super) fn verify_independent(&self, rebuilt: &RebuiltSources) {
        let pending = rebuilt
            .procedure_method(self.independent.revision.entity_id)
            .unwrap();
        assert_eq!(pending.procedure.revision, self.independent.revision);
        assert_eq!(pending.procedure.state, ProcedureState::NeedsRevalidation);
        assert!(pending.procedure.confirmation.is_none());
        let archived = rebuilt
            .procedure_revision(&self.independent.revision)
            .unwrap();
        assert_eq!(archived.procedure.state, ProcedureState::Confirmed);
        let proof = archived.procedure.confirmation.unwrap();
        assert_eq!(proof.reference, self.extra_sources[2]);
        assert!(
            rebuilt
                .resolve(&proof.reference)
                .unwrap()
                .exact_text
                .is_some()
        );
        assert!(
            rebuilt
                .confirmed_procedures(None)
                .unwrap()
                .methods
                .is_empty()
        );
    }

    pub(super) fn verify_full(&self, rebuilt: &RebuiltSources) {
        self.verify_independent(rebuilt);
        assert_eq!(rebuilt.procedure_recovery.examples, 3);
        assert_eq!(rebuilt.procedure_recovery.candidates, 2);
        assert_eq!(rebuilt.procedure_recovery.method_revisions, 4);
        assert_eq!(rebuilt.procedure_recovery.methods_pending_review, 1);
        for expected in &self.examples {
            let actual = rebuilt.procedure_example(expected.id).unwrap();
            assert_eq!(actual.fingerprint, expected.fingerprint);
            assert_eq!(actual.input.event_ids, expected.input.event_ids);
        }
        let current = self.derived.revision.entity_id;
        assert!(rebuilt.procedure_method(current).is_err());
        assert!(rebuilt.procedure_candidate(current).is_err());
        let archived = rebuilt.procedure_revision(&self.derived.revision).unwrap();
        assert_eq!(archived.procedure.state, ProcedureState::Confirmed);
        assert_eq!(
            archived.procedure.confirmation.unwrap().reference,
            self.extra_sources[0]
        );
        assert_eq!(
            rebuilt
                .procedure_candidate(self.unadopted)
                .unwrap()
                .result
                .candidate
                .state,
            ProcedureState::Candidate,
        );
    }
}
