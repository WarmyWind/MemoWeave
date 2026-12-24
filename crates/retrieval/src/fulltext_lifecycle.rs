use super::*;
use crate::lifecycle::{expiry_command, require_due};
use memoweave_domain::ports::*;
use memoweave_ingestion::DependentTextImpact;
use memoweave_storage::TxContext;
impl FulltextIndex {
    pub(crate) fn expire_source_text(
        &self,
        source: &SourceRef,
        deadline_ms: i64,
        epochs: Epochs,
        due: &dyn Fn() -> bool,
    ) -> Result<u64, RetrievalError> {
        let _edit = self.edits.lock().map_err(|_| RetrievalError::Persistence)?;
        let key = source.idempotency_key();
        let spec = expiry_command("lexical", source, deadline_ms, epochs);
        let receipt = self.writer.command(&spec, || require_due(due), |tx| {
            tx.execute("DELETE FROM ret_fulltext WHERE rowid IN (SELECT rowid FROM ret_search_documents WHERE source_key=?1)", [&key])?;
            tx.execute("DELETE FROM ret_exact_terms WHERE document_key IN (SELECT document_key FROM ret_search_documents WHERE source_key=?1)", [&key])?;
            let removed = tx.execute("DELETE FROM ret_search_documents WHERE source_key=?1", [&key])?;
            tx.emit("retrieval.text.expired.lexical", json!({"source":source,"deadline_ms":deadline_ms,"documents":removed}))?;
            Ok(json!(removed))
        }).map_err(|_| RetrievalError::Persistence)?;
        receipt.result.as_u64().ok_or(RetrievalError::Persistence)
    }

    pub(crate) fn expire_dependent_text(
        &self,
        spec: &CommandSpec,
        affected: &[DependentTextImpact],
        due: &dyn Fn() -> bool,
    ) -> Result<u64, RetrievalError> {
        let _edit = self.edits.lock().map_err(|_| RetrievalError::Persistence)?;
        let receipt = self.writer.command(spec, || require_due(due), |tx| {
            let mut removed = 0;
            for item in affected {
                let rows = tx.query_map(
                    "SELECT rowid,document_key FROM ret_search_documents WHERE source_key=?1
                     AND json_extract(document_json,'$.reference.source_revision.revision_id')=?2
                     AND json_extract(document_json,'$.reference.locator.kind')='text'
                     AND CASE json_extract(document_json,'$.reference.locator.unit.kind')
                         WHEN 'transcript_segment' THEN ?3 ELSE ?4 END",
                    rusqlite::params![item.source.idempotency_key(), item.revision.revision_id.to_string(), item.transcript, item.excerpt],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
                )?;
                for (rowid, key) in &rows {
                    remove_document(tx, *rowid, key)?;
                }
                removed += rows.len();
            }
            tx.emit("retrieval.text.dependencies-expired.lexical", json!({"documents": removed}))?;
            Ok(json!(removed))
        }).map_err(|_| RetrievalError::Persistence)?;
        receipt.result.as_u64().ok_or(RetrievalError::Persistence)
    }
    pub(crate) fn lifecycle_sources(&self) -> &Arc<SourceStore> {
        &self.sources
    }
    pub(crate) fn lifecycle_journal_ready(&self) -> bool {
        self.reader.query(|db| db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='ret_lifecycle_operations'", [], |r|r.get::<_,i64>(0))).is_ok_and(|n|n==1)
    }
    pub(crate) fn lifecycle_record(
        &self,
        c: &LifecycleCommand,
        complete: bool,
        gate: &dyn Fn() -> bool,
    ) -> Result<bool, RetrievalError> {
        let input_hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(c).map_err(|_| RetrievalError::Invalid)?)
        );
        let spec = CommandSpec {
            idempotency_key: format!("ret:lifecycle:{}:{complete}", c.operation_id),
            input_hash: input_hash.clone(),
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        let result = self.writer.command(&spec, || if gate() {Ok(())} else {Err(StorageError::Rejected("ret-lifecycle-authority".into()))}, |tx| {
            let old = tx.query_map("SELECT input_hash,complete FROM ret_lifecycle_operations WHERE operation_id=?1", [c.operation_id.to_string()], |r|Ok((r.get::<_,String>(0)?,r.get::<_,bool>(1)?)))?;
            if let Some((hash, done)) = old.first() {
                if hash != &input_hash {return Err(StorageError::Conflict);}
                if *done {return Ok(json!(true));}
            }
            tx.execute("INSERT INTO ret_lifecycle_operations(operation_id,input_hash,complete) VALUES(?1,?2,?3) ON CONFLICT(operation_id) DO UPDATE SET complete=excluded.complete", rusqlite::params![c.operation_id.to_string(),input_hash,complete])?;
            Ok(json!(complete))
        }).map_err(|_|RetrievalError::Persistence)?;
        // A recorded first phase is not a completed cleanup. Check the current
        // journal too: STO may replay the original phase result after a retry.
        if result.result == json!(true) {
            return Ok(true);
        }
        self.reader
            .query(|db| {
                db.query_row(
                    "SELECT complete FROM ret_lifecycle_operations WHERE operation_id=?1",
                    [c.operation_id.to_string()],
                    |r| r.get(0),
                )
            })
            .map_err(|_| RetrievalError::Persistence)
    }
    /// Search terms and vectors are rebuildable projections, not portable
    /// business records. Still check the actual selected source scope so an
    /// exclusion response cannot refresh an unauthorized export operation.
    pub(crate) fn check_portable_exclusion(
        &self,
        c: &LifecycleCommand,
    ) -> Result<(), RetrievalError> {
        for source in &c.targets {
            self.sources
                .current(source, &UseScope::LongTerm)
                .map_err(|_| RetrievalError::Unavailable)?;
        }
        Ok(())
    }
    pub fn lifecycle_ready(&self) -> bool {
        self.sources.capabilities().cleanup
    }
    fn lifecycle_documents(
        &self,
        c: &LifecycleCommand,
    ) -> Result<Vec<(i64, SearchDocument)>, RetrievalError> {
        let affected = self
            .sources
            .lifecycle_affected(&c.targets)
            .map_err(|_| RetrievalError::Unavailable)?;
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT rowid,document_json FROM ret_search_documents",
                    [],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                )
            })
            .map_err(|_| RetrievalError::Persistence)?;
        let mut out = vec![];
        for (rowid, raw) in rows {
            let doc: SearchDocument =
                serde_json::from_str(&raw).map_err(|_| RetrievalError::Persistence)?;
            if affected.includes(&doc.reference) {
                out.push((rowid, doc));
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
            .map(|(_, d)| LifecycleDependency {
                object_id: d.revision.entity_id,
                revision: Some(d.revision.clone()),
                sources: vec![d.reference.source.clone()],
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
        self.temporary
            .lock()
            .map_err(|_| RetrievalError::Persistence)?
            .clear();
        self.temporary_operations
            .lock()
            .map_err(|_| RetrievalError::Persistence)?
            .clear();
        let _edit = self.edits.lock().map_err(|_| RetrievalError::Persistence)?;
        let rows = self.lifecycle_documents(c)?;
        let raw = serde_json::to_vec(c).map_err(|_| RetrievalError::Invalid)?;
        let spec = CommandSpec {
            idempotency_key: format!("ret:lifecycle-fts:{}", c.operation_id),
            input_hash: format!("{:x}", Sha256::digest(raw)),
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer
            .command(
                &spec,
                || {
                    if gate() {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("ret-lifecycle-authority".into()))
                    }
                },
                |tx| {
                    for (rowid, doc) in &rows {
                        remove_document(tx, *rowid, &doc.document_key)?;
                    }
                    tx.emit(
                        "retrieval.lifecycle.lexical",
                        json!({"operation_id":c.operation_id,"documents":rows.len()}),
                    )?;
                    Ok(json!(true))
                },
            )
            .map_err(|_| RetrievalError::Persistence)?;
        Ok(())
    }
}

fn remove_document(tx: &TxContext<'_>, rowid: i64, key: &str) -> Result<(), StorageError> {
    tx.execute("DELETE FROM ret_fulltext WHERE rowid=?1", [rowid])?;
    tx.execute("DELETE FROM ret_exact_terms WHERE document_key=?1", [key])?;
    tx.execute("DELETE FROM ret_search_documents WHERE rowid=?1", [rowid])?;
    Ok(())
}
