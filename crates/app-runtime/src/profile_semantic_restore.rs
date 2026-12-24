//! Rebuild local semantic projections against the verified receiving scope.
use super::{MigrationReplayError, source_restore::RecipientScope};
use crate::{
    desktop_semantic_admission::{
        LocalIndexBuild, SemanticAdmission, semantic_catalog, semantic_documents,
    },
    event_details::stable_id,
    profile::ProfileError,
    temporary_runs::source_proof_digest,
    work_registry::{RootWorkRegistry, WorkGate},
};
use memoweave_domain::{Epochs, JobId, RunId, SourceRef, TimeMark};
use memoweave_ingestion::{EvidenceRef, SourceRecord, SourceStore};
use memoweave_memory::MemoryRepository;
use memoweave_model_gateway::{
    BoundModelInput, JobBoundLocalProvider, LocalProvider, ModelJobPermit,
};
use memoweave_policy::{Channel, Resource, Stage, UseScope};
use memoweave_retrieval::{
    QuerySpec, RetrievalError,
    index_generation::{GenerationPlan, VectorSpace, generation_manifest},
    semantic::{SemanticIndex, SemanticQuery, SemanticResult},
};
use memoweave_storage::{ModuleWriter, Storage};
use std::sync::{Arc, Mutex};

struct ActiveQuestion {
    source: SourceRef,
    run: RunId,
    epochs: Epochs,
    digest: String,
    live: WorkGate,
}

#[derive(Default)]
pub(super) struct RecoveryQuestions {
    active: Mutex<Option<ActiveQuestion>>,
}

impl RecoveryQuestions {
    pub(super) fn permits(&self, record: &SourceRecord) -> bool {
        self.active.lock().is_ok_and(|slot| {
            slot.as_ref().is_some_and(|active| {
                record.use_scope == (UseScope::RunOnly { run_id: active.run })
                    && record.source == active.source
                    && source_proof_digest(record).as_ref() == Some(&active.digest)
                    && (active.live)()
            })
        })
    }

    fn permits_query(&self, query: &SemanticQuery) -> bool {
        self.active.lock().is_ok_and(|slot| {
            slot.as_ref().is_some_and(|active| {
                let scope = UseScope::RunOnly { run_id: active.run };
                query.query_source.source == active.source
                    && query.processing_epochs == active.epochs
                    && query.operation_use_scope.as_ref() == Some(&scope)
                    && query.input_use_scope.as_ref() == Some(&scope)
                    && (active.live)()
            })
        })
    }

    fn admit<'a>(
        &'a self,
        sources: &'a SourceStore,
        record: &SourceRecord,
        live: WorkGate,
    ) -> Result<QuestionLease<'a>, RetrievalError> {
        let UseScope::RunOnly { run_id } = record.use_scope else {
            return Err(RetrievalError::Invalid);
        };
        let digest = source_proof_digest(record).ok_or(RetrievalError::Invalid)?;
        let mut slot = self
            .active
            .lock()
            .map_err(|_| RetrievalError::Unavailable)?;
        if slot.is_some() || !live() {
            return Err(RetrievalError::Unavailable);
        }
        *slot = Some(ActiveQuestion {
            source: record.source.clone(),
            run: run_id,
            epochs: record.epochs.clone(),
            digest,
            live,
        });
        Ok(QuestionLease {
            admission: self,
            sources,
            run: run_id,
        })
    }
}

struct QuestionLease<'a> {
    admission: &'a RecoveryQuestions,
    sources: &'a SourceStore,
    run: RunId,
}

impl Drop for QuestionLease<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.admission.active.lock() {
            active.take();
        }
        let _ = self.sources.end_run(self.run);
    }
}

pub(super) struct SemanticRecoveryIndex {
    receiver: Arc<RecipientScope>,
    sources: Arc<SourceStore>,
    index: SemanticIndex,
    writer: ModuleWriter,
    admission: Arc<SemanticAdmission>,
    questions: Arc<RecoveryQuestions>,
    works: Arc<RootWorkRegistry>,
    build: Mutex<()>,
    handoff: RunId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticRecoveryReceipt {
    pub generation: Option<RunId>,
    pub sources: u32,
    pub documents: u64,
    pub vectors: u64,
    pub candidate_commit_sequence: u64,
}

pub struct RebuiltSemantic {
    index: Arc<SemanticRecoveryIndex>,
    model: Arc<LocalProvider>,
    epochs: Epochs,
    pub receipt: SemanticRecoveryReceipt,
}

impl SemanticRecoveryIndex {
    pub(super) fn new(
        storage: &Storage,
        receiver: Arc<RecipientScope>,
        sources: Arc<SourceStore>,
        memory: Arc<MemoryRepository>,
        questions: Arc<RecoveryQuestions>,
        handoff: RunId,
    ) -> Result<Arc<Self>, ProfileError> {
        let writer = storage
            .module_writer("RET")
            .map_err(|_| ProfileError::Storage)?;
        let admission = SemanticAdmission::new();
        let exact_plan = admission.clone();
        let exact_document = admission.clone();
        let active_question = questions.clone();
        let index = SemanticIndex::new(
            writer.clone(),
            storage.read_view(),
            sources.clone(),
            memory,
            Arc::new(move |plan| exact_plan.generation(plan)),
            Arc::new(move |request| exact_document.document(request)),
            Arc::new(move |query| {
                query.query.use_scope == UseScope::LongTerm && active_question.permits_query(query)
            }),
        );
        Ok(Arc::new(Self {
            receiver,
            sources,
            index,
            writer,
            admission,
            questions,
            works: RootWorkRegistry::new(2).map_err(|_| ProfileError::Storage)?,
            build: Mutex::new(()),
            handoff,
        }))
    }

    pub(super) fn rebuild(
        self: &Arc<Self>,
        model: Arc<LocalProvider>,
        authority: WorkGate,
    ) -> Result<RebuiltSemantic, MigrationReplayError> {
        let _serial = self
            .build
            .try_lock()
            .map_err(|_| RetrievalError::Unavailable)?;
        let stamp = self
            .receiver
            .current(Stage::Persist)
            .ok_or(RetrievalError::Unavailable)?;
        let receiver = self.receiver.clone();
        let bound = stamp.clone();
        let live: WorkGate = Arc::new(move || {
            authority()
                && receiver.current(Stage::Persist).as_ref() == Some(&bound)
                && receiver.current(Stage::QueryDisplay).as_ref() == Some(&bound)
        });
        let space = VectorSpace::from_manifest(model.manifest())?;
        let receipt = self
            .works
            .execute(UseScope::LongTerm, live, |work| {
                let cancel = work.cancellation_signal();
                let live: WorkGate = Arc::new(move || work.is_live());
                let catalog = semantic_catalog(&self.sources, &live)?;
                if !catalog.complete {
                    return Err(RetrievalError::Unavailable.into());
                }
                let documents =
                    semantic_documents(&catalog).map_err(|_| RetrievalError::Invalid)?;
                let mut receipt = SemanticRecoveryReceipt {
                    generation: None,
                    sources: catalog.sources,
                    documents: documents.len() as u64,
                    vectors: 0,
                    candidate_commit_sequence: 0,
                };
                if !documents.is_empty() {
                    let manifest = generation_manifest(&documents)?;
                    let active = self.index.active(&UseScope::LongTerm).ok();
                    let restored = active.as_ref().filter(|record| {
                        record.plan.space == space
                            && record.plan.processing_epochs == stamp.epochs
                            && record.plan.expected_documents == receipt.documents
                            && record.plan.expected_manifest_sha256 == manifest
                    });
                    let sources = self.sources.clone();
                    let checked = live.clone();
                    let catalog_current: WorkGate = Arc::new(move || {
                        semantic_catalog(&sources, &checked).is_ok_and(|current| {
                            current.complete && current.manifest_sha256 == catalog.manifest_sha256
                        })
                    });
                    let generation = if let Some(record) = restored {
                        if !catalog_current() {
                            return Err(RetrievalError::Stale.into());
                        }
                        record.plan.generation
                    } else {
                        let previous = active.map(|record| record.plan.generation);
                        let generation = stable_id(&(
                            "migration-semantic-v1",
                            self.handoff,
                            previous,
                            &stamp.epochs,
                            &space,
                            &manifest,
                        ));
                        let plan = GenerationPlan {
                            generation,
                            space: space.clone(),
                            expected_documents: receipt.documents,
                            expected_manifest_sha256: manifest,
                            use_scope: UseScope::LongTerm,
                            processing_epochs: stamp.epochs.clone(),
                        };
                        self.admission
                            .build_local(LocalIndexBuild {
                                index: &self.index,
                                plan: &plan,
                                documents: &documents,
                                model: model.clone(),
                                job: JobId::try_from(generation.as_uuid())
                                    .map_err(|_| RetrievalError::Invalid)?,
                                cancel,
                                live: live.clone(),
                                catalog_current,
                                reuse_unchanged: false,
                            })
                            .map_err(|_| RetrievalError::Unavailable)?;
                        generation
                    };
                    receipt.generation = Some(generation);
                    receipt.vectors = self.index.active_vector_count(generation)?;
                    if receipt.vectors < receipt.documents {
                        return Err(RetrievalError::Persistence.into());
                    }
                }
                receipt.candidate_commit_sequence = self
                    .writer
                    .memory_seq()
                    .map_err(|_| ProfileError::Storage)?;
                Ok::<_, MigrationReplayError>(receipt)
            })
            .map_err(|_| RetrievalError::Unavailable)??;
        Ok(RebuiltSemantic {
            index: self.clone(),
            model,
            epochs: stamp.epochs,
            receipt,
        })
    }
}

impl RebuiltSemantic {
    pub fn search(&self, text: &str, limit: u32) -> Result<SemanticResult, RetrievalError> {
        let query = QuerySpec {
            schema_version: 1,
            query_id: RunId::new(),
            revision: 1,
            text: text.into(),
            event_refs: vec![],
            project_hint: None,
            period: None,
            known_at: None,
            use_scope: UseScope::LongTerm,
        };
        query.validate()?;
        if !(1..=100).contains(&limit) {
            return Err(RetrievalError::Invalid);
        }
        let generation = self.receipt.generation.ok_or(RetrievalError::Unavailable)?;
        let stamp = self
            .index
            .receiver
            .current(Stage::QueryDisplay)
            .filter(|stamp| stamp.epochs == self.epochs)
            .ok_or(RetrievalError::Unavailable)?;
        let active = self.index.index.active(&UseScope::LongTerm)?;
        if active.plan.generation != generation || active.plan.processing_epochs != self.epochs {
            return Err(RetrievalError::Stale);
        }
        let receiver = self.index.receiver.clone();
        let bound = stamp.clone();
        let authority: WorkGate =
            Arc::new(move || receiver.current(Stage::QueryDisplay).as_ref() == Some(&bound));
        let run = RunId::new();
        let scope = UseScope::RunOnly { run_id: run };
        self.index
            .works
            .execute(scope.clone(), authority, |work| {
                let index = &self.index;
                let record = crate::question_source::record(
                    text,
                    index.receiver.profile.identity().device,
                    Resource {
                        channel: Channel::TextInput,
                        id: "migration-local-semantic-query".into(),
                    },
                    run,
                    stamp.epochs.clone(),
                    TimeMark {
                        utc: chrono::Utc::now(),
                        original_timezone: "UTC".into(),
                        uncertainty_ms: 0,
                    },
                    "接管后本机检索",
                );
                let cancel = work.cancellation_signal();
                let live: WorkGate = Arc::new(move || work.is_live());
                let _question = index
                    .questions
                    .admit(&index.sources, &record, live.clone())?;
                let reference = crate::question_source::publish(
                    &index.sources,
                    record,
                    text,
                    &|_| Ok(()),
                    &|| live(),
                )
                .map_err(|_| RetrievalError::Unavailable)?;
                let job = JobId::try_from(query.query_id.as_uuid())
                    .map_err(|_| RetrievalError::Invalid)?;
                let provider = bound_query_provider(
                    self.model.clone(),
                    job,
                    &stamp.epochs,
                    &scope,
                    &reference,
                    cancel,
                    live,
                )?;
                let result = index.index.search(
                    &SemanticQuery {
                        query,
                        processing_epochs: stamp.epochs,
                        operation_use_scope: Some(scope.clone()),
                        input_use_scope: Some(scope),
                        query_source: reference,
                        limit,
                        ephemeral_query: false,
                    },
                    &provider,
                )?;
                if result.generation != generation {
                    return Err(RetrievalError::Stale);
                }
                Ok(result)
            })
            .map_err(|_| RetrievalError::Unavailable)?
    }
}

fn bound_query_provider(
    model: Arc<LocalProvider>,
    job: JobId,
    epochs: &Epochs,
    scope: &UseScope,
    reference: &EvidenceRef,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    live: WorkGate,
) -> Result<JobBoundLocalProvider, RetrievalError> {
    JobBoundLocalProvider::new(
        model,
        ModelJobPermit {
            job,
            epochs: epochs.clone(),
            use_scope: scope.clone(),
            inputs: vec![BoundModelInput {
                source: reference.source.clone(),
                revision: reference.source_revision.clone(),
            }],
        },
        cancel,
        Arc::new(move |_| live()),
    )
    .map_err(|_| RetrievalError::Unavailable)
}
