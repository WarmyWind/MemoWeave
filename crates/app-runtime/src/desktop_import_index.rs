//! Native import output -> replaceable RET projection. An operation can index
//! only the exact request admitted while its real parent job remains live.
use crate::work_registry::WorkGate;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::UseScope;
use memoweave_retrieval::{fulltext::*, semantic::text_chunks};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
pub(crate) struct ImportIndexAuthority {
    active: Mutex<BTreeMap<RunId, (String, WorkGate)>>,
    on_indexed: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}
#[derive(Clone)]
pub(crate) struct ImportIndexPort {
    pub index: Arc<FulltextIndex>,
    pub authority: Arc<ImportIndexAuthority>,
}
fn digest(request: &IndexRequest) -> Option<String> {
    Some(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(request).ok()?)
    ))
}
impl ImportIndexAuthority {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            active: Mutex::new(BTreeMap::new()),
            on_indexed: Mutex::new(None),
        })
    }
    pub fn set_on_indexed(&self, callback: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.on_indexed.lock() {
            *slot = Some(callback);
        }
    }
    pub fn allows(&self, request: &IndexRequest) -> bool {
        self.active.lock().is_ok_and(|rows| {
            rows.get(&request.operation)
                .is_some_and(|(expected, live)| {
                    Some(expected) == digest(request).as_ref() && live()
                })
        })
    }
    pub fn index(
        &self,
        index: &FulltextIndex,
        record: &SourceRecord,
        view: &RepresentationView,
        epochs: Epochs,
        live: WorkGate,
    ) -> Result<usize, ()> {
        self.index_source(index, record, view, epochs, live, |_| RunId::new())
    }

    pub(crate) fn rebuild(
        &self,
        index: &FulltextIndex,
        record: &SourceRecord,
        view: &RepresentationView,
        epochs: Epochs,
        live: WorkGate,
        handoff: RunId,
    ) -> Result<usize, ()> {
        let prefix = format!(
            "restore-lexical-v1:{handoff}:{}:{}:",
            epochs.policy, epochs.deletion
        );
        self.index_source(index, record, view, epochs, live, |key| {
            let mut hasher = Sha256::new();
            hasher.update(prefix.as_bytes());
            hasher.update(key.as_bytes());
            let mut bytes = [0; 16];
            bytes.copy_from_slice(&hasher.finalize()[..16]);
            bytes[6] = (bytes[6] & 0x0f) | 0x80;
            bytes[8] = (bytes[8] & 0x3f) | 0x80;
            RunId::try_from(uuid::Uuid::from_bytes(bytes)).expect("versioned UUID")
        })
    }

    fn index_source(
        &self,
        index: &FulltextIndex,
        record: &SourceRecord,
        view: &RepresentationView,
        epochs: Epochs,
        live: WorkGate,
        operation: impl Fn(&str) -> RunId,
    ) -> Result<usize, ()> {
        if record.use_scope != UseScope::LongTerm
            || view.source != record.source
            || view.revision != record.revision
            || !live()
        {
            return Err(());
        }
        let _snapshot = index
            .source_read_snapshot(&record.source, &record.revision, &record.use_scope)
            .map_err(|_| ())?;
        let units = if matches!(record.kind, SourceKind::ImportedImage | SourceKind::Screen)
            && let Some(full) =
                memoweave_ingestion::import_media::image_text_projection(view).map_err(|_| ())?
        {
            vec![full]
        } else {
            view.units
                .iter()
                .filter(|u| !u.text.trim().is_empty())
                .collect()
        };
        let mut requests = Vec::new();
        for unit in units {
            for (start, end, _) in text_chunks(&unit.text, 480).map_err(|_| ())? {
                if requests.len() >= 4096 || !live() {
                    return Err(());
                }
                let reference = EvidenceRef {
                    source: record.source.clone(),
                    source_revision: record.revision.clone(),
                    locator: EvidenceLocator::Text {
                        unit: unit.unit.clone(),
                        start_char: start,
                        end_char: end,
                    },
                };
                let key = format!(
                    "root-import:{}",
                    format_args!(
                        "{:x}",
                        Sha256::digest(serde_json::to_vec(&reference).map_err(|_| ())?)
                    )
                );
                requests.push(IndexRequest {
                    operation: operation(&key),
                    document_key: key,
                    reference,
                    project: None,
                    catalog_ids: vec![],
                    use_scope: UseScope::LongTerm,
                    processing_epochs: epochs.clone(),
                });
            }
        }
        let mut count = 0usize;
        struct ClearBatch<'a> {
            book: &'a ImportIndexAuthority,
            operations: Vec<RunId>,
        }
        impl Drop for ClearBatch<'_> {
            fn drop(&mut self) {
                if let Ok(mut rows) = self.book.active.lock() {
                    for op in &self.operations {
                        rows.remove(op);
                    }
                }
            }
        }
        for chunk in requests.chunks(64) {
            if !live() {
                return Err(());
            }
            let mut batch_ops = Vec::with_capacity(chunk.len());
            let mut batch = Vec::with_capacity(chunk.len());
            for req in chunk {
                let expected = digest(req).ok_or(())?;
                batch_ops.push(req.operation);
                batch.push((req.operation, expected));
            }
            {
                let mut rows = self.active.lock().map_err(|_| ())?;
                if rows.len().saturating_add(batch.len()) > 64 {
                    return Err(());
                }
                for (op, expected) in batch {
                    rows.insert(op, (expected, live.clone()));
                }
            }
            let _clear = ClearBatch {
                book: self,
                operations: batch_ops,
            };
            index.upsert_batch(chunk.to_vec()).map_err(|_| ())?;
            count += chunk.len();
            if count.is_multiple_of(128)
                && std::env::var("MEMOWEAVE_IMPORT_TRACE").as_deref() == Ok("1")
            {
                eprintln!("native_import_index rows={count}");
            }
        }
        if !live() {
            return Err(());
        }
        if count > 0
            && let Ok(slot) = self.on_indexed.lock()
            && let Some(callback) = slot.as_ref().cloned()
        {
            drop(slot);
            callback();
        }
        Ok(count)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    #[test]
    fn serialized_operation_does_not_authorize_changed_scope_source_fields_or_a_closed_parent() {
        let book = ImportIndexAuthority::new();
        let parent = Arc::new(AtomicBool::new(true));
        let bit = parent.clone();
        let request = IndexRequest {
            operation: RunId::new(),
            document_key: "native-bound-document".into(),
            reference: EvidenceRef {
                source: SourceRef {
                    device_id: DeviceId::new(),
                    stream_id: StreamId::new(),
                    sequence: 1,
                },
                source_revision: RevisionRef {
                    entity_id: EntityId::new(),
                    revision_id: RevisionId::new(),
                    number: 2,
                },
                locator: EvidenceLocator::Text {
                    unit: DocumentUnit::Text,
                    start_char: 0,
                    end_char: 8,
                },
            },
            project: None,
            catalog_ids: vec![],
            use_scope: UseScope::LongTerm,
            processing_epochs: Epochs {
                policy: 2,
                deletion: 1,
            },
        };
        assert!(!book.allows(&request));
        book.active.lock().unwrap().insert(
            request.operation,
            (
                digest(&request).unwrap(),
                Arc::new(move || bit.load(Ordering::Acquire)),
            ),
        );
        assert!(book.allows(&request));
        let encoded = serde_json::to_value(&request).unwrap();
        let mutations = [
            ("document_key", serde_json::json!("other-document")),
            (
                "use_scope",
                serde_json::json!({"kind":"run_only","run_id":RunId::new()}),
            ),
            (
                "processing_epochs",
                serde_json::json!({"policy":3,"deletion":1}),
            ),
            ("project", serde_json::json!(EntityId::new())),
            ("catalog_ids", serde_json::json!([EntityId::new()])),
            ("operation", serde_json::json!(RunId::new())),
        ];
        for (field, value) in mutations {
            let mut forged = encoded.clone();
            forged[field] = value;
            assert!(
                !book.allows(&serde_json::from_value(forged).unwrap()),
                "{field}"
            );
        }
        let mut forged = request.clone();
        forged.reference.source_revision.number += 1;
        assert!(!book.allows(&forged));
        parent.store(false, Ordering::Release);
        assert!(!book.allows(&request));
        parent.store(true, Ordering::Release);
        book.active.lock().unwrap().remove(&request.operation);
        assert!(!book.allows(&request));
    }
}
