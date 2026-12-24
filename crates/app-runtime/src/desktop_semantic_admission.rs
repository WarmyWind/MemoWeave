//! Exact Root generation and document proofs, scoped to actual native work.
use crate::work_registry::WorkGate;
use memoweave_domain::{JobId, RunId};
use memoweave_ingestion::{IngestionError, SourceStore, TextCatalog};
use memoweave_model_gateway::{
    BoundModelInput, JobBoundLocalProvider, LocalProvider, ModelJobPermit,
};
use memoweave_retrieval::{
    index_generation::{GenerationDocument, GenerationPlan},
    semantic::{SemanticIndex, SemanticIndexRequest},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
type Proof = (String, WorkGate);
pub(crate) struct SemanticAdmission {
    plans: Mutex<BTreeMap<RunId, Proof>>,
    documents: Mutex<BTreeMap<JobId, Proof>>,
}

fn digest(value: &impl serde::Serialize) -> Option<String> {
    Some(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).ok()?)
    ))
}

fn unavailable() -> memoweave_desktop::UiError {
    memoweave_desktop::error("semantic_admission_unavailable", "本机索引工作证明已失效。")
}

pub(crate) fn semantic_catalog(
    sources: &SourceStore,
    live: &WorkGate,
) -> Result<TextCatalog, IngestionError> {
    sources.long_term_text_catalog(1_000_000, 100_000, 256 << 20, || live())
}

pub(crate) fn semantic_documents(
    catalog: &TextCatalog,
) -> Result<Vec<GenerationDocument>, memoweave_desktop::UiError> {
    catalog
        .references
        .iter()
        .map(|reference| {
            Ok(GenerationDocument {
                key: format!(
                    "root-semantic:{}",
                    digest(reference).ok_or_else(unavailable)?
                ),
                reference: reference.clone(),
                project: None,
            })
        })
        .collect()
}

pub(crate) struct LocalIndexBuild<'a> {
    pub index: &'a SemanticIndex,
    pub plan: &'a GenerationPlan,
    pub documents: &'a [GenerationDocument],
    pub model: Arc<LocalProvider>,
    pub job: JobId,
    pub cancel: Arc<AtomicBool>,
    pub live: WorkGate,
    pub catalog_current: WorkGate,
    pub reuse_unchanged: bool,
}

impl SemanticAdmission {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            plans: Mutex::new(BTreeMap::new()),
            documents: Mutex::new(BTreeMap::new()),
        })
    }
    pub fn generation(&self, plan: &GenerationPlan) -> bool {
        self.plans.lock().is_ok_and(|p| {
            p.get(&plan.generation)
                .is_some_and(|(hash, live)| digest(plan).as_ref() == Some(hash) && live())
        })
    }
    pub fn document(&self, request: &SemanticIndexRequest) -> bool {
        self.documents.lock().is_ok_and(|p| {
            p.get(&request.operation)
                .is_some_and(|(hash, live)| digest(request).as_ref() == Some(hash) && live())
        })
    }
    pub fn with_generation<T>(
        &self,
        plan: &GenerationPlan,
        live: WorkGate,
        work: impl FnOnce() -> Result<T, memoweave_desktop::UiError>,
    ) -> Result<T, memoweave_desktop::UiError> {
        if !live() {
            return Err(unavailable());
        }
        let hash = digest(plan).ok_or_else(unavailable)?;
        {
            let mut rows = self.plans.lock().map_err(|_| unavailable())?;
            if rows.len() >= 8 || rows.contains_key(&plan.generation) {
                return Err(unavailable());
            }
            rows.insert(plan.generation, (hash, live));
        }
        struct Clear<'a>(&'a SemanticAdmission, RunId);
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                if let Ok(mut r) = self.0.plans.lock() {
                    r.remove(&self.1);
                }
            }
        }
        let _clear = Clear(self, plan.generation);
        work()
    }
    pub fn with_document<T>(
        &self,
        request: &SemanticIndexRequest,
        live: WorkGate,
        work: impl FnOnce() -> Result<T, memoweave_desktop::UiError>,
    ) -> Result<T, memoweave_desktop::UiError> {
        if !live() {
            return Err(unavailable());
        }
        let hash = digest(request).ok_or_else(unavailable)?;
        {
            let mut rows = self.documents.lock().map_err(|_| unavailable())?;
            if rows.len() >= 64 || rows.contains_key(&request.operation) {
                return Err(unavailable());
            }
            rows.insert(request.operation, (hash, live));
        }
        struct Clear<'a>(&'a SemanticAdmission, JobId);
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                if let Ok(mut r) = self.0.documents.lock() {
                    r.remove(&self.1);
                }
            }
        }
        let _clear = Clear(self, request.operation);
        work()
    }

    pub fn build_local(
        &self,
        build: LocalIndexBuild<'_>,
    ) -> Result<u64, memoweave_desktop::UiError> {
        let validating = Arc::new(AtomicBool::new(false));
        let check_catalog = validating.clone();
        let live = build.live.clone();
        let generation_live: WorkGate = Arc::new(move || {
            live() && (!check_catalog.load(Ordering::Acquire) || (build.catalog_current)())
        });
        let plan = build.plan;
        self.with_generation(plan, generation_live, || {
            build.index.begin(plan.clone()).map_err(|_| unavailable())?;
            let mut vectors = 0;
            for document in build.documents {
                let input = ModelJobPermit {
                    job: build.job,
                    epochs: plan.processing_epochs.clone(),
                    use_scope: plan.use_scope.clone(),
                    inputs: vec![BoundModelInput {
                        source: document.reference.source.clone(),
                        revision: document.reference.source_revision.clone(),
                    }],
                };
                let proof = digest(&input).ok_or_else(unavailable)?;
                let live = build.live.clone();
                let provider = JobBoundLocalProvider::new(
                    build.model.clone(),
                    input,
                    build.cancel.clone(),
                    Arc::new(move |p| live() && digest(p).as_ref() == Some(&proof)),
                )
                .map_err(|_| unavailable())?;
                let request = SemanticIndexRequest {
                    operation: build.job,
                    generation: plan.generation,
                    document: document.clone(),
                    use_scope: plan.use_scope.clone(),
                    processing_epochs: plan.processing_epochs.clone(),
                };
                vectors += self.with_document(&request, build.live.clone(), || {
                    build
                        .index
                        .upsert_with_reuse(&request, &provider, build.reuse_unchanged)
                        .map_err(|_| unavailable())
                })? as u64;
            }
            validating.store(true, Ordering::Release);
            build
                .index
                .activate(plan.generation, &plan.use_scope)
                .map_err(|_| unavailable())?;
            Ok(vectors)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_domain::*;
    use memoweave_ingestion::{DocumentUnit, EvidenceLocator, EvidenceRef};
    use memoweave_policy::UseScope;
    use memoweave_retrieval::index_generation::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    #[test]
    fn generation_and_document_proofs_are_exact_live_and_released_on_error() {
        let admission = SemanticAdmission::new();
        let plan = GenerationPlan {
            generation: RunId::new(),
            space: VectorSpace {
                model_identity: "a".repeat(64),
                tokenizer_identity: "test-only".into(),
                dimension: 512,
                max_tokens: 512,
                chunker: CHUNKER_ID.into(),
            },
            expected_documents: 1,
            expected_manifest_sha256: "b".repeat(64),
            use_scope: UseScope::LongTerm,
            processing_epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
        };
        let document = SemanticIndexRequest {
            operation: JobId::new(),
            generation: plan.generation,
            document: GenerationDocument {
                key: "test".into(),
                reference: EvidenceRef {
                    source: SourceRef {
                        device_id: DeviceId::new(),
                        stream_id: StreamId::new(),
                        sequence: 1,
                    },
                    source_revision: RevisionRef {
                        entity_id: EntityId::new(),
                        revision_id: RevisionId::new(),
                        number: 1,
                    },
                    locator: EvidenceLocator::Text {
                        unit: DocumentUnit::UserStatement,
                        start_char: 0,
                        end_char: 1,
                    },
                },
                project: None,
            },
            use_scope: UseScope::LongTerm,
            processing_epochs: plan.processing_epochs.clone(),
        };
        assert!(!admission.generation(&plan) && !admission.document(&document));
        let open = Arc::new(AtomicBool::new(true));
        let gate = open.clone();
        let result: Result<(), _> = admission.with_generation(
            &plan,
            Arc::new(move || gate.load(Ordering::Acquire)),
            || {
                assert!(admission.generation(&plan));
                let mut changed = plan.clone();
                changed.expected_documents = 2;
                assert!(!admission.generation(&changed));
                changed = plan.clone();
                changed.processing_epochs.policy += 1;
                assert!(!admission.generation(&changed));
                admission.with_document(&document, Arc::new(|| true), || {
                    assert!(admission.document(&document));
                    let mut changed = document.clone();
                    changed.document.reference.source_revision.number += 1;
                    assert!(!admission.document(&changed));
                    changed = document.clone();
                    changed.use_scope = UseScope::RunOnly {
                        run_id: RunId::new(),
                    };
                    assert!(!admission.document(&changed));
                    Ok(())
                })?;
                assert!(!admission.document(&document));
                open.store(false, Ordering::Release);
                assert!(!admission.generation(&plan));
                Err(memoweave_desktop::error("test_abort", "controlled"))
            },
        );
        assert!(result.is_err());
        assert!(!admission.generation(&plan));
        assert!(
            admission.plans.lock().unwrap().is_empty()
                && admission.documents.lock().unwrap().is_empty()
        );
    }
}
