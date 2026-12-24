//! Exact native job-result admission for the real TSK owner. Not serializable.
use crate::work_registry::WorkGate;
use memoweave_domain::RunId;
use memoweave_tasks::TaskRepository;
use memoweave_tasks::assignment::{AssignmentBatch, AssignmentReceipt, TaskError};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
pub(crate) struct TaskAdmission {
    active: Mutex<BTreeMap<RunId, (String, WorkGate)>>,
}
fn digest(batch: &AssignmentBatch) -> Option<String> {
    Some(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(batch).ok()?)
    ))
}
impl TaskAdmission {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            active: Mutex::new(BTreeMap::new()),
        })
    }
    pub fn allows(&self, batch: &AssignmentBatch) -> bool {
        self.active.lock().is_ok_and(|rows| {
            rows.get(&batch.operation)
                .is_some_and(|(hash, live)| digest(batch).as_ref() == Some(hash) && live())
        })
    }
    pub fn adopt(
        &self,
        tasks: &TaskRepository,
        batch: AssignmentBatch,
        live: WorkGate,
    ) -> Result<AssignmentReceipt, TaskError> {
        if !live() {
            return Err(TaskError::Unavailable);
        }
        let hash = digest(&batch).ok_or(TaskError::Invalid)?;
        {
            let mut rows = self.active.lock().map_err(|_| TaskError::Persistence)?;
            if rows.len() >= 64 || rows.contains_key(&batch.operation) {
                return Err(TaskError::Unavailable);
            }
            rows.insert(batch.operation, (hash, live));
        }
        struct Clear<'a> {
            owner: &'a TaskAdmission,
            id: RunId,
        }
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                if let Ok(mut rows) = self.owner.active.lock() {
                    rows.remove(&self.id);
                }
            }
        }
        let _clear = Clear {
            owner: self,
            id: batch.operation,
        };
        tasks.adopt(batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_domain::*;
    use memoweave_ingestion::*;
    use memoweave_policy::UseScope;
    use memoweave_understanding::extraction::ExtractionResult;
    use std::sync::atomic::{AtomicBool, Ordering};
    #[test]
    fn serialized_batch_cannot_change_job_source_scope_model_or_owner_and_closed_parent_denies() {
        let revision = RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        };
        let batch = AssignmentBatch {
            operation: RunId::new(),
            current_user: EntityId::new(),
            change_binding: None,
            extraction: ExtractionResult {
                operation_id: JobId::new(),
                model_identity: "actual-native-model-slot".into(),
                input: EvidenceRef {
                    source: SourceRef {
                        device_id: DeviceId::new(),
                        stream_id: StreamId::new(),
                        sequence: 1,
                    },
                    source_revision: revision,
                    locator: EvidenceLocator::Text {
                        unit: DocumentUnit::Text,
                        start_char: 0,
                        end_char: 5,
                    },
                },
                proposals: vec![],
                catalog_revisions: vec![],
                processing_epochs: Epochs {
                    policy: 2,
                    deletion: 1,
                },
                use_scope: UseScope::LongTerm,
            },
        };
        let book = TaskAdmission::new();
        assert!(!book.allows(&batch));
        let active = Arc::new(AtomicBool::new(true));
        let flag = active.clone();
        book.active.lock().unwrap().insert(
            batch.operation,
            (
                digest(&batch).unwrap(),
                Arc::new(move || flag.load(Ordering::Acquire)),
            ),
        );
        assert!(book.allows(&batch));
        let mut changed = batch.clone();
        changed.current_user = EntityId::new();
        assert!(!book.allows(&changed));
        let mut changed = batch.clone();
        changed.extraction.use_scope = UseScope::RunOnly {
            run_id: RunId::new(),
        };
        assert!(!book.allows(&changed));
        let mut changed = batch.clone();
        changed.extraction.processing_epochs.policy += 1;
        assert!(!book.allows(&changed));
        let mut changed = batch.clone();
        changed.extraction.input.source_revision.number += 1;
        assert!(!book.allows(&changed));
        let mut changed = batch.clone();
        changed.extraction.model_identity = "other-model".into();
        assert!(!book.allows(&changed));
        active.store(false, Ordering::Release);
        assert!(!book.allows(&batch));
        book.active.lock().unwrap().clear();
        active.store(true, Ordering::Release);
        assert!(!book.allows(&batch));
    }
}
