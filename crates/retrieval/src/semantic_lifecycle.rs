use super::*;
use crate::lifecycle::{expiry_command, require_due};
use memoweave_domain::ports::*;
use memoweave_ingestion::DependentTextImpact;
use memoweave_storage::TxContext;
impl SemanticIndex {
    pub(crate) fn expire_source_text(
        &self,
        source: &SourceRef,
        deadline_ms: i64,
        epochs: Epochs,
        due: &dyn Fn() -> bool,
    ) -> Result<(u64, u64), RetrievalError> {
        let _edit = self.edits.lock().map_err(persistence)?;
        let spec = expiry_command("semantic", source, deadline_ms, epochs);
        let receipt = self.writer.command(&spec, || require_due(due), |tx| {
            let matching = tx.query_map(
                "SELECT generation_id,document_key FROM ret_semantic_documents WHERE json_extract(metadata_json,'$.reference.source.device_id')=?1 AND json_extract(metadata_json,'$.reference.source.stream_id')=?2 AND json_extract(metadata_json,'$.reference.source.sequence')=?3",
                rusqlite::params![source.device_id.to_string(),source.stream_id.to_string(),source.sequence as i64],
                |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?)),
            )?;
            let generations = matching.iter().map(|(generation, _)| generation.clone()).collect::<BTreeSet<_>>();
            for (generation, key) in &matching {
                remove_document(tx, generation, key)?;
            }
            retire_generations(tx, &generations)?;
            tx.emit("retrieval.text.expired.semantic", json!({"source":source,"deadline_ms":deadline_ms,"documents":matching.len(),"generations":generations.len()}))?;
            Ok(json!([matching.len(), generations.len()]))
        }).map_err(persistence)?;
        let result: (u64, u64) = serde_json::from_value(receipt.result).map_err(persistence)?;
        if !receipt.replayed && result.1 != 0 {
            self.invalidate_vector_cache()?;
        }
        Ok(result)
    }
    pub(crate) fn expire_dependent_text(
        &self,
        spec: &CommandSpec,
        affected: &[DependentTextImpact],
        due: &dyn Fn() -> bool,
    ) -> Result<(u64, u64), RetrievalError> {
        let _edit = self.edits.lock().map_err(persistence)?;
        let receipt = self
            .writer
            .command(
                spec,
                || require_due(due),
                |tx| {
                    let mut removed = 0;
                    let mut generations = BTreeSet::new();
                    for item in affected {
                        let rows = tx.query_map(
                            "SELECT generation_id,document_key FROM ret_semantic_documents
                     WHERE json_extract(metadata_json,'$.reference.source.device_id')=?1
                       AND json_extract(metadata_json,'$.reference.source.stream_id')=?2
                       AND json_extract(metadata_json,'$.reference.source.sequence')=?3
                       AND json_extract(metadata_json,'$.reference.source_revision.revision_id')=?4
                       AND json_extract(metadata_json,'$.reference.locator.kind')='text'
                       AND CASE json_extract(metadata_json,'$.reference.locator.unit.kind')
                           WHEN 'transcript_segment' THEN ?5 ELSE ?6 END",
                            rusqlite::params![
                                item.source.device_id.to_string(),
                                item.source.stream_id.to_string(),
                                item.source.sequence as i64,
                                item.revision.revision_id.to_string(),
                                item.transcript,
                                item.excerpt
                            ],
                            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                        )?;
                        removed += rows.len();
                        for (generation, key) in rows {
                            remove_document(tx, &generation, &key)?;
                            generations.insert(generation);
                        }
                    }
                    retire_generations(tx, &generations)?;
                    tx.emit(
                        "retrieval.text.dependencies-expired.semantic",
                        json!({"documents": removed, "generations": generations.len()}),
                    )?;
                    Ok(json!([removed, generations.len()]))
                },
            )
            .map_err(persistence)?;
        let result: (u64, u64) = serde_json::from_value(receipt.result).map_err(persistence)?;
        if !receipt.replayed && result.1 != 0 {
            self.invalidate_vector_cache()?;
        }
        Ok(result)
    }
    pub(crate) fn lifecycle_sources(&self) -> &Arc<SourceStore> {
        &self.sources
    }
    pub(crate) fn lifecycle_ready(&self) -> bool {
        self.reader.query(|db|db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('ret_generations','ret_generation_heads','ret_semantic_documents','ret_embeddings')",[],|r|r.get::<_,i64>(0))).is_ok_and(|n|n==4)
    }
    fn lifecycle_documents(
        &self,
        c: &LifecycleCommand,
    ) -> Result<Vec<(String, String, GenerationDocument)>, RetrievalError> {
        let affected = self
            .sources
            .lifecycle_affected(&c.targets)
            .map_err(unavailable)?;
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT generation_id,document_key,metadata_json FROM ret_semantic_documents",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )
            })
            .map_err(persistence)?;
        let mut out = vec![];
        for (generation, key, raw) in rows {
            let d: GenerationDocument = serde_json::from_str(&raw).map_err(persistence)?;
            if affected.includes(&d.reference) {
                out.push((generation, key, d));
            }
        }
        Ok(out)
    }
    pub fn lifecycle_inspect(
        &self,
        c: &LifecycleCommand,
    ) -> Result<Vec<LifecycleDependency>, RetrievalError> {
        Ok(self
            .lifecycle_documents(c)?
            .into_iter()
            .map(|(_, _, d)| LifecycleDependency {
                object_id: d.reference.source_revision.entity_id,
                revision: Some(d.reference.source_revision),
                sources: vec![d.reference.source],
                canonical_groups: vec![],
            })
            .collect())
    }
    pub fn lifecycle_clean(&self, c: &LifecycleCommand) -> Result<(), RetrievalError> {
        self.lifecycle_clean_checked(c, &|| true)
    }
    pub(crate) fn lifecycle_clean_checked(
        &self,
        c: &LifecycleCommand,
        gate: &dyn Fn() -> bool,
    ) -> Result<(), RetrievalError> {
        if !gate() {
            return Err(RetrievalError::Unavailable);
        }
        self.invalidate_vector_cache()?;
        self.temporary.lock().map_err(persistence)?.clear();
        let _edit = self.edits.lock().map_err(persistence)?;
        let rows = self.lifecycle_documents(c)?;
        let generations = rows.iter().map(|r| r.0.clone()).collect::<BTreeSet<_>>();
        let spec = CommandSpec {
            idempotency_key: format!("ret:lifecycle-semantic:{}", c.operation_id),
            input_hash: hash(c)?,
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||if gate(){Ok(())}else{Err(StorageError::Rejected("ret-lifecycle-authority".into()))},|tx|{
   for (generation,key,_) in &rows { remove_document(tx, generation, key)?; }
   retire_generations(tx, &generations)?;
   tx.emit("retrieval.lifecycle.semantic",json!({"operation_id":c.operation_id,"documents":rows.len(),"rebuild_generations":generations.len()}))?;Ok(json!(true))
  }).map_err(persistence)?;
        Ok(())
    }
}

fn remove_document(tx: &TxContext<'_>, generation: &str, key: &str) -> Result<(), StorageError> {
    tx.execute(
        "DELETE FROM ret_embeddings WHERE generation_id=?1 AND document_key=?2",
        [generation, key],
    )?;
    tx.execute(
        "DELETE FROM ret_semantic_documents WHERE generation_id=?1 AND document_key=?2",
        [generation, key],
    )?;
    Ok(())
}

fn retire_generations(
    tx: &memoweave_storage::TxContext<'_>,
    generations: &BTreeSet<String>,
) -> Result<(), StorageError> {
    for generation in generations {
        tx.execute(
            "DELETE FROM ret_generation_heads WHERE generation_id=?1",
            [generation],
        )?;
        let records = tx.query_map(
            "SELECT record_json FROM ret_generations WHERE generation_id=?1",
            [generation],
            |r| r.get::<_, String>(0),
        )?;
        for raw in records {
            let mut record: GenerationRecord = serde_json::from_str(&raw)
                .map_err(|_| StorageError::Rejected("semantic-generation-metadata".into()))?;
            record.state = GenerationState::Retired;
            tx.execute(
                "UPDATE ret_generations SET record_json=?1 WHERE generation_id=?2",
                [
                    serde_json::to_string(&record).map_err(|_| {
                        StorageError::Rejected("semantic-generation-metadata".into())
                    })?,
                    generation.clone(),
                ],
            )?;
        }
    }
    Ok(())
}
