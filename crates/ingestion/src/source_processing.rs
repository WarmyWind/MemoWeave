//! A processing position is minted by the source owner after its actual durable state is Understood.
use super::*;

#[derive(Debug, Clone)]
pub struct SourceProcessingReceipt {
    source: SourceRef,
    revision: RevisionRef,
    memory_seq: u64,
}
impl SourceProcessingReceipt {
    pub fn source(&self) -> &SourceRef {
        &self.source
    }
    pub fn revision(&self) -> &RevisionRef {
        &self.revision
    }
    pub fn memory_seq(&self) -> u64 {
        self.memory_seq
    }
}
impl SourceStore {
    /// No caller-supplied sequence. Received/Parsing/MemoryPending/partial results cannot mint this proof.
    /// The composition root marks Understood only after its required processing consumers have committed.
    pub fn processing_receipt(
        &self,
        source: &SourceRef,
        scope: &UseScope,
    ) -> Result<SourceProcessingReceipt, IngestionError> {
        let _serial = self.writes.lock().map_err(persist)?;
        let current = self.current(source, scope)?;
        if *scope != UseScope::LongTerm || current.processing != ProcessingState::Understood {
            return Err(IngestionError::Invalid);
        }
        let spec = CommandSpec {
            idempotency_key: format!(
                "ing:processed-proof:{}:{}",
                source.idempotency_key(),
                current.revision.revision_id
            ),
            input_hash: hash(&json!({"source":source,"revision":current.revision})),
            epochs: current.epochs.clone(),
            compare_and_swap: vec![],
        };
        let commit = self
            .writer
            .command(
                &spec,
                || {
                    self.allowed(&current, scope, Stage::QueryDisplay)
                        .map_err(|_| StorageError::Rejected("source_processing_denied".into()))
                },
                |tx| {
                    tx.emit(
                        "source.processed",
                        json!({"source":source,"revision":current.revision}),
                    )?;
                    Ok(json!({"source":source,"revision":current.revision}))
                },
            )
            .map_err(persist)?;
        Ok(SourceProcessingReceipt {
            source: source.clone(),
            revision: current.revision,
            memory_seq: commit.memory_seq,
        })
    }
    pub fn verify_processing_receipt(
        &self,
        receipt: &SourceProcessingReceipt,
        scope: &UseScope,
    ) -> Result<(), IngestionError> {
        let current = self.current(receipt.source(), scope)?;
        if *scope != UseScope::LongTerm
            || current.revision != *receipt.revision()
            || current.processing != ProcessingState::Understood
        {
            return Err(IngestionError::Conflict);
        }
        Ok(())
    }
}
